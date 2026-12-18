import type { Socket } from 'node:net'

import { serverNetwork } from '../relay/server-status.js'
import { Handshake } from './handshake.js'
import { resolveGameplayServer, type ServerTarget } from './server.js'

const SETUP_TIMEOUT_MS = 10_000
const IDLE_TIMEOUT_MS = 120_000
const STALL_TIMEOUT_MS = 30_000
const MAX_FRAME = 1024 * 1024
const MAX_QUEUE_BYTES = 4 * MAX_FRAME
const MAX_QUEUE_FRAMES = 512
const PAUSE_AT = 512 * 1024
const RESUME_AT = 128 * 1024

type Destination = Awaited<ReturnType<typeof resolveGameplayServer>>

/** One WebSocket session carries exactly one Minecraft TCP stream. */
export function bridgeGameplay(
	client: WebSocket,
	target: ServerTarget,
	signal: AbortSignal,
	release: () => void,
) {
	client.binaryType = 'arraybuffer'
	let handshake: Handshake | undefined = new Handshake(target)
	let upstream: Socket | undefined
	let connected = false
	let ended = false
	let blocked = false
	const lifetime = new AbortController()
	const pending: Buffer[] = []
	let queuedBytes = 0
	let setupTimer = setTimeout(() => finish(4008, 'Handshake timeout'), SETUP_TIMEOUT_MS)
	let addressTimer: NodeJS.Timeout | undefined
	let drainTimer: NodeJS.Timeout | undefined
	let resumeTimer: NodeJS.Timeout | undefined

	function finish(code: number, reason: string) {
		if (ended) return
		ended = true
		release()
		lifetime.abort()
		clearTimeout(setupTimer)
		clearTimeout(addressTimer)
		clearTimeout(drainTimer)
		clearInterval(resumeTimer)
		pending.length = 0
		signal.removeEventListener('abort', disconnect)
		client.removeEventListener('close', disconnect)
		client.removeEventListener('error', disconnect)
		client.removeEventListener('message', receive)
		upstream?.destroy()
		if (client.readyState < 2) client.close(code, reason)
	}

	function disconnect() {
		finish(1000, 'Disconnected')
	}

	function flush() {
		if (!connected || !upstream || ended || blocked) return
		while (pending.length) {
			const chunk = pending.shift()!
			queuedBytes -= chunk.length
			try {
				if (upstream.write(chunk)) continue
			} catch {
				return finish(4011, 'Server write failed')
			}
			if (ended) return
			blocked = true
			drainTimer = setTimeout(() => finish(4008, 'Server stalled'), STALL_TIMEOUT_MS)
			return
		}
	}

	function send(chunk: Buffer) {
		if (ended) return
		if (client.readyState !== 1) return disconnect()
		if (chunk.length > MAX_FRAME || client.bufferedAmount + chunk.length > MAX_QUEUE_BYTES)
			return finish(4009, 'Client queue limit')
		try {
			client.send(Uint8Array.from(chunk))
		} catch {
			return finish(4011, 'Client send failed')
		}
		if (ended || client.bufferedAmount < PAUSE_AT || resumeTimer) return
		upstream!.pause()
		const deadline = Date.now() + STALL_TIMEOUT_MS
		resumeTimer = setInterval(() => {
			if (client.bufferedAmount <= RESUME_AT) {
				clearInterval(resumeTimer)
				resumeTimer = undefined
				upstream!.resume()
			} else if (Date.now() >= deadline) finish(4008, 'Client stalled')
		}, 20)
	}

	/** Never resolve the name again or retry after any bytes have been passed to TCP. */
	function connect(destination: Destination) {
		const { addresses, port } = destination
		if (ended) return
		const candidate = addresses.shift()
		if (!candidate) return finish(4011, 'Server unavailable')
		try {
			const socket = serverNetwork.connect({
				host: candidate.address,
				family: candidate.family,
				port,
			})
			upstream = socket
			if (addresses.length) addressTimer = setTimeout(() => socket.destroy(), 2500)
			socket.on('error', () => socket.destroy())
			socket.once('close', (hadError) => {
				if (ended) return
				clearTimeout(addressTimer)
				if (!connected) return connect(destination)
				if (hadError) finish(4011, 'Server disconnected')
				else disconnect()
			})
			socket.once('connect', () => {
				if (ended || socket.destroyed || socket !== upstream) return
				connected = true
				clearTimeout(addressTimer)
				clearTimeout(setupTimer)
				socket.setNoDelay(true)
				socket.setTimeout(IDLE_TIMEOUT_MS, () => finish(4008, 'Idle connection'))
				socket.on('data', send)
				socket.on('drain', () => {
					clearTimeout(drainTimer)
					blocked = false
					flush()
				})
				flush()
			})
		} catch {
			finish(4011, 'Server unavailable')
		}
	}

	function receive(event: MessageEvent) {
		if (ended) return
		const data: unknown = event.data
		if (!(data instanceof ArrayBuffer || ArrayBuffer.isView(data)))
			return finish(4003, 'Binary messages required')
		if (
			!data.byteLength ||
			data.byteLength > MAX_FRAME ||
			pending.length >= MAX_QUEUE_FRAMES ||
			queuedBytes + data.byteLength + (upstream?.writableLength ?? 0) > MAX_QUEUE_BYTES
		)
			return finish(4009, 'Server queue limit')
		const chunk =
			data instanceof ArrayBuffer
				? Buffer.from(data)
				: Buffer.from(new Uint8Array(data.buffer, data.byteOffset, data.byteLength))
		pending.push(chunk)
		queuedBytes += chunk.length
		if (!handshake) return flush()

		const status = handshake.read(chunk)
		if (status === 'pending') return
		if (status === 'invalid') return finish(4002, 'Invalid Minecraft handshake')
		handshake = undefined
		clearTimeout(setupTimer)
		setupTimer = setTimeout(() => finish(4008, 'Connection timeout'), SETUP_TIMEOUT_MS)
		resolveGameplayServer(target, lifetime.signal).then(connect, () =>
			finish(4011, 'Server unavailable'),
		)
	}

	client.addEventListener('message', receive)
	client.addEventListener('close', disconnect)
	client.addEventListener('error', disconnect)
	signal.addEventListener('abort', disconnect, { once: true })
	if (signal.aborted || client.readyState >= 2) disconnect()
}
