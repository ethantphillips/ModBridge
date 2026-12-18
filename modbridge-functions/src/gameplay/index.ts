import { upgradeWebSocket } from '@neon/functions'
import { createHash, timingSafeEqual } from 'node:crypto'

import { bridgeGameplay } from './bridge.js'
import { serverTarget } from './server.js'

function digest(value: string) {
	return createHash('sha256').update(value).digest()
}

function authorized(request: Request, token: string) {
	const header = request.headers.get('authorization') ?? ''
	if (!header.startsWith('Bearer ') || header.length > 263) return false
	return timingSafeEqual(digest(header.slice(7)), digest(token))
}

function reject(status: number): Response {
	return new Response(null, {
		status,
		headers: {
			'Cache-Control': 'no-store',
			...(status === 401 ? { 'WWW-Authenticate': 'Bearer' } : {}),
		},
	})
}

export default {
	async fetch(request: Request): Promise<Response> {
		const target = serverTarget()
		const token = process.env.GAMEPLAY_TOKEN
		if (
			!target ||
			!token ||
			!/^[A-Za-z0-9._~+\/-]{32,256}={0,2}$/.test(token) ||
			token.length > 256
		)
			return reject(503)
		if (!authorized(request, token)) return reject(401)

		const url = new URL(request.url)
		if (request.method !== 'GET') return reject(405)
		if (url.search || url.hash || request.signal.aborted) return reject(400)
		if (url.pathname === '/config') {
			return Response.json(target, { headers: { 'Cache-Control': 'private, no-store' } })
		}
		if (url.pathname !== '/play') return reject(404)
		if (request.headers.get('upgrade')?.toLowerCase() !== 'websocket') return reject(426)

		try {
			const { socket, response } = upgradeWebSocket(request)
			bridgeGameplay(socket, target, request.signal)
			return response
		} catch {
			return reject(400)
		}
	},
}
