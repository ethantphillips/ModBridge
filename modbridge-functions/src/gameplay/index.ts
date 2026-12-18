import { upgradeWebSocket } from '@neon/functions'

import { bridgeGameplay } from './bridge.js'
import { serverTarget } from './server.js'

const MAX_SESSIONS = 8
const REQUESTS_PER_MINUTE = 60

function reject(status: number, retryAfter?: number): Response {
	return new Response(null, {
		status,
		headers: {
			'Cache-Control': 'no-store',
			...(retryAfter ? { 'Retry-After': String(retryAfter) } : {}),
		},
	})
}

/** Bound admission per worker without storing client addresses or trusting forwarded headers. */
export function createGameplayHandler() {
	const admitted: number[] = []
	let active = 0

	async function fetch(request: Request): Promise<Response> {
		const target = serverTarget()
		if (!target) return reject(503)
		const server = request.headers.get('x-modbridge-server')
		if (request.headers.has('origin') || server?.toLowerCase() !== target.host.toLowerCase())
			return reject(403)

		const url = new URL(request.url)
		if (request.method !== 'GET') return reject(405)
		if (url.search || url.hash || request.signal.aborted) return reject(400)
		if (url.pathname !== '/config' && url.pathname !== '/play') return reject(404)
		if (url.pathname === '/play' && request.headers.get('upgrade')?.toLowerCase() !== 'websocket')
			return reject(426)

		const now = Date.now()
		while (admitted.length && admitted[0] <= now - 60_000) admitted.shift()
		if (admitted.length >= REQUESTS_PER_MINUTE)
			return reject(429, Math.ceil((admitted[0] + 60_000 - now) / 1000))
		if (url.pathname === '/play' && active >= MAX_SESSIONS) return reject(429, 1)
		admitted.push(now)

		if (url.pathname === '/config') {
			return Response.json(target, { headers: { 'Cache-Control': 'private, no-store' } })
		}

		active++
		let released = false
		function release() {
			if (released) return
			released = true
			active--
		}

		try {
			const { socket, response } = upgradeWebSocket(request)
			bridgeGameplay(socket, target, request.signal, release)
			return response
		} catch {
			release()
			return reject(400)
		}
	}

	return { fetch }
}

export default createGameplayHandler()
