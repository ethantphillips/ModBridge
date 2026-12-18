import { upgradeWebSocket } from '@neon/functions'
import { randomBytes } from 'node:crypto'
import { EventEmitter, once } from 'node:events'
import { createConnection, createServer, type Socket } from 'node:net'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { WebSocket as WsClient, WebSocketServer } from 'ws'

import { createGameplayHandler } from '../src/gameplay/index.js'
import { serverNetwork } from '../src/relay/server-status.js'

vi.mock('@neon/functions', () => ({ upgradeWebSocket: vi.fn() }))

const host = 'mc.example.org'
const first = { address: '93.184.216.34', family: 4 }
const second = { address: '2606:4700:4700::1111', family: 6 }
const upgrade = { status: 101 } as Response

class Client extends EventTarget {
	readyState = 1
	bufferedAmount = 0
	send = vi.fn()
	close = vi.fn((_code?: number, _reason?: string) => {
		this.readyState = 3
		this.dispatchEvent(new Event('close'))
	})

	message(data: unknown) {
		this.dispatchEvent(new MessageEvent('message', { data }))
	}
}

class Peer extends EventEmitter {
	destroyed = false
	writableLength = 0
	pause = vi.fn()
	resume = vi.fn()
	setNoDelay = vi.fn()
	setTimeout = vi.fn()
	write = vi.fn((_chunk: Buffer) => true)
	destroy = vi.fn(() => {
		if (this.destroyed) return
		this.destroyed = true
		this.emit('close', false)
	})
}

let gameplay: ReturnType<typeof createGameplayHandler>
let client: Client
let peers: Peer[]
let controller: AbortController

function request(
	path = '/play',
	server: string | null = host,
	websocket = true,
	extra: Record<string, string> = {},
) {
	return gameplay.fetch(
		new Request('https://gameplay.example' + path, {
			headers: {
				...(server === null ? {} : { 'x-modbridge-server': server }),
				...(websocket ? { Upgrade: 'websocket' } : {}),
				...extra,
			},
			signal: controller.signal,
		}),
	)
}

function handshake(address = host, port = 25113, state = 2) {
	const bytes = Buffer.from(address)
	return Buffer.concat([
		Buffer.from([bytes.length + 7, 0, 0xff, 0x05, bytes.length]),
		bytes,
		Buffer.from([port >> 8, port & 255, state]),
	])
}

async function connected() {
	await request()
	client.message(handshake())
	await vi.advanceTimersByTimeAsync(0)
	const peer = peers[0]
	peer.emit('connect')
	return peer
}

beforeEach(() => {
	vi.useFakeTimers()
	gameplay = createGameplayHandler()
	vi.stubEnv('GAMEPLAY_HOST', host)
	vi.stubEnv('GAMEPLAY_PORT', '25113')
	controller = new AbortController()
	client = new Client()
	peers = []
	vi.mocked(upgradeWebSocket).mockReturnValue({
		socket: client as unknown as WebSocket,
		response: upgrade,
	})
	vi.spyOn(serverNetwork, 'lookup').mockResolvedValue([first])
	vi.spyOn(serverNetwork, 'resolveSrv').mockResolvedValue([])
	vi.spyOn(serverNetwork, 'connect').mockImplementation(() => {
		const peer = new Peer()
		peers.push(peer)
		return peer as unknown as Socket
	})
})

afterEach(() => {
	controller.abort()
	vi.restoreAllMocks()
	vi.clearAllMocks()
	vi.unstubAllEnvs()
	vi.useRealTimers()
})

describe('Gameplay endpoint', () => {
	it.each([
		['GAMEPLAY_PORT', '1023'],
		['GAMEPLAY_PORT', '65536'],
		['GAMEPLAY_PORT', ''],
		['GAMEPLAY_PORT', '2e4'],
		['GAMEPLAY_HOST', 'localhost'],
		['GAMEPLAY_HOST', '127.0.0.1'],
		['GAMEPLAY_HOST', 'mc.example.org:25113'],
	])('fails closed when %s is misconfigured (%s)', async (key, value) => {
		vi.stubEnv(key, value)
		expect((await request()).status).toBe(503)
		expect(upgradeWebSocket).not.toHaveBeenCalled()
	})

	it.each(['/config', '/play'])(
		'requires the fixed server header on %s and denies browsers',
		async (path) => {
			for (const server of [null, '', 'another.example', host + ':25113', host + '.evil.example']) {
				const response = await request(path, server, true, { Authorization: 'Bearer ignored' })
				expect(response.status).toBe(403)
				expect(await response.text()).toBe('')
				expect(response.headers.has('www-authenticate')).toBe(false)
			}
			for (const origin of ['', 'null', 'https://example.org']) {
				expect((await request(path, host, true, { Origin: origin })).status).toBe(403)
			}
			expect(serverNetwork.lookup).not.toHaveBeenCalled()
			expect(upgradeWebSocket).not.toHaveBeenCalled()
		},
	)

	it('accepts a case-insensitive header but uses the canonical server on the wire', async () => {
		const config = await request('/config', host.toUpperCase(), false)
		expect(await config.json()).toEqual({ host, port: 25113 })
		expect(await request('/play', host.toUpperCase())).toBe(upgrade)
		client.message(handshake())
		await vi.advanceTimersByTimeAsync(0)
		expect(serverNetwork.lookup).toHaveBeenCalledWith(host, { all: true, verbatim: true })
		expect(serverNetwork.connect).toHaveBeenCalledWith({
			host: first.address,
			family: 4,
			port: 25113,
		})
	})

	it('rejects alternate routes, query parameters and non-WebSocket play requests', async () => {
		expect((await request('/play?host=another.example')).status).toBe(400)
		expect((await request('/play', undefined, false)).status).toBe(426)
		expect((await request('/unknown')).status).toBe(404)
		expect(upgradeWebSocket).not.toHaveBeenCalled()
	})

	it('returns only the original fixed host and port without caching', async () => {
		const config = await request('/config', undefined, false)
		expect(config.status).toBe(200)
		expect(config.headers.get('Cache-Control')).toContain('no-store')
		expect(await config.json()).toEqual({ host, port: 25113 })
		expect(serverNetwork.lookup).not.toHaveBeenCalled()
		expect(serverNetwork.connect).not.toHaveBeenCalled()
	})
})

describe('Gameplay worker limits', () => {
	async function open() {
		const socket = new Client()
		vi.mocked(upgradeWebSocket).mockReturnValue({
			socket: socket as unknown as WebSocket,
			response: upgrade,
		})
		expect(await request()).toBe(upgrade)
		return socket
	}

	it('bounds simultaneous sessions, including incomplete handshakes, and releases each slot once', async () => {
		vi.mocked(upgradeWebSocket).mockImplementationOnce(() => {
			throw new Error('Invalid upgrade')
		})
		expect((await request()).status).toBe(400)
		const sessions = []
		for (let i = 0; i < 8; i++) sessions.push(await open())
		const busy = await request()
		expect(busy.status).toBe(429)
		expect(busy.headers.get('retry-after')).toBe('1')
		expect(upgradeWebSocket).toHaveBeenCalledTimes(9)
		expect((await request('/config', host, false)).status).toBe(200)
		sessions[0].dispatchEvent(new Event('error'))
		sessions[0].close()
		await open()
		expect((await request()).status).toBe(429)
		sessions[1].close()
		await open()
		sessions[2].message('invalid')
		await open()
		expect((await request()).status).toBe(429)
		await vi.advanceTimersByTimeAsync(10_000)
		expect(vi.getTimerCount()).toBe(0)
		await open()
	})

	it('releases all connected sessions after cancellation or TCP errors', async () => {
		for (let i = 0; i < 8; i++) (await open()).message(handshake())
		await vi.advanceTimersByTimeAsync(0)
		expect(peers).toHaveLength(8)
		for (const peer of peers) peer.emit('connect')
		expect((await request()).status).toBe(429)
		peers[0].emit('error', new Error('Lost connection'))
		await open()
		expect((await request()).status).toBe(429)
		controller.abort()
		expect(peers.every((peer) => peer.destroyed)).toBe(true)
		controller = new AbortController()
		for (let i = 0; i < 8; i++) await open()
		expect((await request()).status).toBe(429)
	})

	it('bounds requests across routes and ignores spoofed forwarded addresses', async () => {
		for (let i = 0; i < 59; i++) {
			const response = await request('/config', host, false, { 'X-Forwarded-For': '192.0.2.' + i })
			expect(response.status).toBe(200)
		}
		await vi.advanceTimersByTimeAsync(10_000)
		const socket = await open()
		socket.close()
		expect((await request('/config', host, false)).status).toBe(429)
		const limited = await request('/play', host, true, { 'X-Forwarded-For': '198.51.100.5' })
		expect(limited.status).toBe(429)
		expect(limited.headers.get('retry-after')).toBe('50')
		expect(upgradeWebSocket).toHaveBeenCalledOnce()
		expect((await request('/config', null, false)).status).toBe(403)
		await vi.advanceTimersByTimeAsync(50_000)
		await open()
	})
})

describe('Minecraft TCP bridge', () => {
	it('waits for a full handshake, pins the validated IP and preserves the entire stream', async () => {
		expect(await request()).toBe(upgrade)
		const hello = handshake(host, 25565, 1)
		const payload = Buffer.concat([hello, Buffer.from([1, 0])])
		client.message(payload.subarray(0, 1))
		client.message(payload.subarray(1, hello.length - 1))
		expect(serverNetwork.lookup).not.toHaveBeenCalled()
		client.message(payload.subarray(hello.length - 1))
		client.message(new Uint8Array([0x80, 0xff, 0x00]).buffer)
		await vi.advanceTimersByTimeAsync(0)
		expect(serverNetwork.lookup).toHaveBeenCalledWith(host, { all: true, verbatim: true })
		expect(serverNetwork.resolveSrv).not.toHaveBeenCalled()
		expect(serverNetwork.connect).toHaveBeenCalledWith({
			host: first.address,
			family: 4,
			port: 25113,
		})
		const [peer] = peers
		expect(peer.write).not.toHaveBeenCalled()
		peer.emit('connect')
		expect(Buffer.concat(peer.write.mock.calls.map(([buf]) => buf))).toEqual(
			Buffer.concat([payload, Buffer.from([0x80, 0xff, 0x00])]),
		)
		const response = randomBytes(64)
		peer.emit('data', response)
		expect(client.send).toHaveBeenCalledWith(Uint8Array.from(response))
		client.close()
		expect(peer.destroy).toHaveBeenCalledOnce()
		expect(vi.getTimerCount()).toBe(0)
	})

	it.each(['FML', 'FML2', 'FML3', 'FML4'])('passes the exact %s handshake', async (marker) => {
		await request()
		const hello = handshake(host + '\0' + marker + '\0')
		client.message(hello)
		await vi.advanceTimersByTimeAsync(0)
		peers[0].emit('connect')
		expect(peers[0].write).toHaveBeenCalledWith(hello)
	})

	it.each([
		['unexpected server', handshake('another.example.org')],
		['hostname case mismatch', handshake(host.toUpperCase())],
		['unrecognized Forge marker', handshake(host + '\0FML5\0')],
		['additional suffix', handshake(host + '\0FML\0other')],
		['unexpected port', handshake(host, 80)],
		['transfer state', handshake(host, 25113, 3)],
		['invalid packet ID', Buffer.from([7, 1, 1, 0, 0, 0, 0, 0])],
		['unterminated VarInt', Buffer.from([0x80, 0x80, 0x80])],
		['oversized handshake', Buffer.from([0x81, 0x04])],
		['text message', host],
		['oversized message', Buffer.alloc(1024 * 1024 + 1)],
	])('rejects %s before DNS or TCP', async (_description, packet) => {
		await request()
		client.message(packet)
		expect(client.close).toHaveBeenCalledOnce()
		expect(serverNetwork.lookup).not.toHaveBeenCalled()
		expect(serverNetwork.connect).not.toHaveBeenCalled()
	})

	it('blocks a mixed public and private DNS response', async () => {
		vi.mocked(serverNetwork.lookup).mockResolvedValue([first, { address: '10.0.0.1', family: 4 }])
		await request()
		client.message(handshake())
		await vi.advanceTimersByTimeAsync(0)
		expect(serverNetwork.connect).not.toHaveBeenCalled()
		expect(client.close).toHaveBeenCalledOnce()
	})

	it('tries a second vetted IP only before a successful connection', async () => {
		vi.mocked(serverNetwork.lookup).mockResolvedValue([first, second, first])
		await request()
		client.message(handshake())
		await vi.advanceTimersByTimeAsync(2500)
		expect(peers[0].destroyed).toBe(true)
		expect(serverNetwork.connect).toHaveBeenLastCalledWith({
			host: second.address,
			family: 6,
			port: 25113,
		})
		peers[1].emit('connect')
		expect(peers[1].write).toHaveBeenCalledWith(handshake())
		peers[1].emit('error', new Error('disconnected'))
		expect(client.close).toHaveBeenCalledOnce()
		expect(serverNetwork.connect).toHaveBeenCalledTimes(2)
		expect(serverNetwork.lookup).toHaveBeenCalledOnce()
	})

	it('does not connect after cancellation during DNS', async () => {
		await request()
		client.message(handshake())
		controller.abort()
		await vi.advanceTimersByTimeAsync(0)
		expect(serverNetwork.connect).not.toHaveBeenCalled()
		expect(vi.getTimerCount()).toBe(0)
	})

	it('closes an incomplete handshake', async () => {
		await request()
		client.message(handshake().subarray(0, 2))
		await vi.advanceTimersByTimeAsync(10_000)
		expect(client.close).toHaveBeenCalledOnce()
		expect(serverNetwork.lookup).not.toHaveBeenCalled()
	})

	it('cleans up a stalled server connection', async () => {
		await request()
		client.message(handshake())
		await vi.advanceTimersByTimeAsync(10_000)
		expect(peers[0].destroyed).toBe(true)
		expect(client.close).toHaveBeenCalledOnce()
	})

	it('limits the pending TCP queue while connecting', async () => {
		await request()
		client.message(handshake())
		await vi.advanceTimersByTimeAsync(0)
		for (let i = 0; i < 4; i++) client.message(Buffer.alloc(1024 * 1024))
		expect(peers[0].destroyed).toBe(true)
		expect(client.close).toHaveBeenCalledWith(4009, expect.any(String))
	})

	it('resumes on TCP drain and terminates a prolonged stall', async () => {
		const peer = await connected()
		peer.write.mockReturnValue(false)
		client.message(Buffer.from([1]))
		client.message(Buffer.from([2]))
		expect(peer.write).toHaveBeenCalledTimes(2)
		peer.emit('drain')
		expect(peer.write).toHaveBeenLastCalledWith(Buffer.from([2]))
		await vi.advanceTimersByTimeAsync(30_000)
		expect(peer.destroyed).toBe(true)
		expect(client.close).toHaveBeenCalledOnce()
	})

	it('pauses TCP for a slow WebSocket, then resumes or times out', async () => {
		const peer = await connected()
		client.bufferedAmount = 700_000
		peer.emit('data', Buffer.from([1]))
		expect(peer.pause).toHaveBeenCalledOnce()
		client.bufferedAmount = 0
		await vi.advanceTimersByTimeAsync(20)
		expect(peer.resume).toHaveBeenCalledOnce()
		client.bufferedAmount = 700_000
		peer.emit('data', Buffer.from([2]))
		await vi.advanceTimersByTimeAsync(30_000)
		expect(peer.destroyed).toBe(true)
		expect(vi.getTimerCount()).toBe(0)
	})

	it('destroys a connected socket when the request aborts', async () => {
		const peer = await connected()
		controller.abort()
		expect(peer.destroyed).toBe(true)
		expect(client.close).toHaveBeenCalledOnce()
	})
})

describe('Minecraft SRV routing', () => {
	beforeEach(() => {
		vi.stubEnv('GAMEPLAY_PORT', '25565')
	})

	function service(name: string, port: number) {
		return [{ name, port, priority: 0, weight: 0 }]
	}

	async function join() {
		await request()
		client.message(handshake(host, 25565))
		await vi.advanceTimersByTimeAsync(0)
	}

	it('keeps the original hostname and port on the wire while resolving each connection anew', async () => {
		vi.mocked(serverNetwork.resolveSrv)
			.mockResolvedValueOnce(service('Dynamic.Exaroton.me.', 25113))
			.mockResolvedValueOnce(service('new.weblatte.io', 31337))
		const config = await request('/config', undefined, false)
		expect(await config.json()).toEqual({ host, port: 25565 })
		expect(serverNetwork.resolveSrv).not.toHaveBeenCalled()
		await join()
		expect(serverNetwork.resolveSrv).toHaveBeenCalledWith('_minecraft._tcp.' + host)
		expect(serverNetwork.lookup).toHaveBeenCalledWith('dynamic.exaroton.me', {
			all: true,
			verbatim: true,
		})
		expect(serverNetwork.connect).toHaveBeenCalledWith({
			host: first.address,
			family: 4,
			port: 25113,
		})
		peers[0].emit('connect')
		expect(peers[0].write).toHaveBeenCalledWith(handshake(host, 25565))
		client.close()
		client = new Client()
		vi.mocked(upgradeWebSocket).mockReturnValue({
			socket: client as unknown as WebSocket,
			response: upgrade,
		})
		await join()
		expect(serverNetwork.resolveSrv).toHaveBeenCalledTimes(2)
		expect(serverNetwork.lookup).toHaveBeenLastCalledWith('new.weblatte.io', {
			all: true,
			verbatim: true,
		})
		expect(serverNetwork.connect).toHaveBeenLastCalledWith({
			host: first.address,
			family: 4,
			port: 31337,
		})
	})

	it.each([
		host,
		'srv.exaroton.com',
		'mc.exaroton.me',
		'gibberfish.exaroton.host',
		'game.eu.weblatte.io',
	])('accepts %s', async (dnsHost) => {
		vi.mocked(serverNetwork.resolveSrv).mockResolvedValue(service(dnsHost, 65535))
		await join()
		expect(serverNetwork.connect).toHaveBeenCalledWith({
			host: first.address,
			family: 4,
			port: 65535,
		})
	})

	it.each(['ENODATA', 'ENOTFOUND', 'empty'])(
		'uses the default port for a missing SRV record (%s)',
		async (code) => {
			if (code !== 'empty') vi.mocked(serverNetwork.resolveSrv).mockRejectedValue({ code })
			await join()
			expect(serverNetwork.lookup).toHaveBeenCalledWith(host, { all: true, verbatim: true })
			expect(serverNetwork.connect).toHaveBeenCalledWith({
				host: first.address,
				family: 4,
				port: 25565,
			})
		},
	)

	it.each([
		['evil.example.org', 25113],
		['badexaroton.me', 25113],
		['srv.exaroton.me.example.org', 25113],
		['srv.exaroton.host.example.org', 25113],
		['badexaroton.host', 25113],
		['.exaroton.me', 25113],
		['exaroton.com', 25113],
		['127.0.0.1', 25113],
		['.', 25113],
		[host, 1023],
		[host, 65536],
	])('rejects unsafe SRV record %s:%i', async (dnsHost, port) => {
		vi.mocked(serverNetwork.resolveSrv).mockResolvedValue(service(dnsHost, port))
		await join()
		expect(client.close).toHaveBeenCalledOnce()
		expect(serverNetwork.lookup).not.toHaveBeenCalled()
		expect(serverNetwork.connect).not.toHaveBeenCalled()
	})

	it('rejects a trusted SRV name that resolves to a private IP', async () => {
		vi.mocked(serverNetwork.resolveSrv).mockResolvedValue(service('game.weblatte.io', 25113))
		vi.mocked(serverNetwork.lookup).mockResolvedValue([{ address: '127.0.0.1', family: 4 }])
		await join()
		expect(serverNetwork.connect).not.toHaveBeenCalled()
		expect(client.close).toHaveBeenCalledOnce()
	})

	it('fails closed on a temporary SRV error', async () => {
		vi.mocked(serverNetwork.resolveSrv).mockRejectedValue({ code: 'ESERVFAIL' })
		await join()
		expect(serverNetwork.lookup).not.toHaveBeenCalled()
		expect(serverNetwork.connect).not.toHaveBeenCalled()
		expect(client.close).toHaveBeenCalledOnce()
	})

	it('rejects a client-selected upstream port before resolving SRV', async () => {
		await request()
		client.message(handshake(host, 25113))
		expect(serverNetwork.resolveSrv).not.toHaveBeenCalled()
		expect(serverNetwork.connect).not.toHaveBeenCalled()
		expect(client.close).toHaveBeenCalledOnce()
	})
})

it('streams arbitrary binary data over local WebSocket and TCP connections', async () => {
	vi.useRealTimers()
	const echo = createServer((socket) => socket.pipe(socket))
	const ws = new WebSocketServer({ host: '127.0.0.1', port: 0, perMessageDeflate: false })
	let browser: WsClient | undefined
	try {
		await Promise.all([once(ws, 'listening'), once(echo.listen(0, '127.0.0.1'), 'listening')])
		const remote = echo.address()
		const relay = ws.address()
		if (!remote || !relay || typeof remote === 'string' || typeof relay === 'string')
			throw new Error('Missing loopback fixture')
		vi.mocked(serverNetwork.connect).mockImplementation(() =>
			createConnection({
				host: '127.0.0.1',
				port: remote.port,
			}),
		)
		ws.once('connection', (socket) => {
			vi.mocked(upgradeWebSocket).mockReturnValue({
				socket: socket as unknown as WebSocket,
				response: upgrade,
			})
			void request()
		})

		browser = new WsClient('ws://127.0.0.1:' + relay.port)
		await once(browser, 'open')
		const input = Buffer.concat([handshake(host + '\0FML3\0'), randomBytes(256 * 1024)])
		const chunks: Buffer[] = []
		let size = 0
		const complete = new Promise<void>((resolve, reject) => {
			browser!.on('error', reject)
			browser!.on('close', () => reject(new Error('Premature disconnect')))
			browser!.on('message', (chunk: Buffer, binary: boolean) => {
				if (!binary) return reject(new Error('Expected binary message'))
				chunks.push(chunk)
				size += chunk.length
				if (size >= input.length) resolve()
			})
		})

		browser.send(input.subarray(0, 2))
		for (let pos = 2; pos < input.length; pos += 16_384) {
			browser.send(input.subarray(pos, pos + 16_384))
		}
		await complete
		expect(Buffer.concat(chunks).equals(input)).toBe(true)
		browser.close()
		await once(browser, 'close')
	} finally {
		controller.abort()
		browser?.terminate()
		for (const socket of ws.clients) socket.terminate()
		await Promise.all([
			new Promise<void>((resolve) => ws.close(() => resolve())),
			new Promise<void>((resolve) => echo.close(() => resolve())),
		])
	}
})
