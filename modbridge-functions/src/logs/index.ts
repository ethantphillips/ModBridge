import { parseTriggerDelivery } from '@neon/functions/triggers'
import { neon } from '@neondatabase/serverless'

import { redactLog } from './redact.js'

const CONTENT_BYTES = 1_048_576
/** A JSON control character can take six bytes even when it decodes to one. */
const BODY_BYTES = CONTENT_BYTES * 6 + 1024
const VERSION = /^(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}(?:-(?:0|[1-9]\d*))?$/
const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i

function reject(status: number, retryAfter?: number) {
	return new Response(null, {
		status,
		headers: {
			'Cache-Control': 'no-store',
			...(retryAfter ? { 'Retry-After': String(retryAfter) } : {}),
		},
	})
}

async function readJson(request: Request, maximum: number) {
	if (!request.body) return reject(400)
	const declared = request.headers.get('content-length')
	if (declared !== null && !/^\d+$/.test(declared)) return reject(400)
	const limit = declared === null ? maximum : Number(declared)
	if (limit > maximum) return reject(413)

	const signal = AbortSignal.any([request.signal, AbortSignal.timeout(10_000)])
	const reader = request.body.getReader()
	const cancel = () => void reader.cancel().catch(() => {})
	signal.addEventListener('abort', cancel, { once: true })
	let value: unknown
	try {
		const buffer = Buffer.allocUnsafe(limit)
		let length = 0
		for (;;) {
			signal.throwIfAborted()
			const chunk = await reader.read()
			if (chunk.done) break
			length += chunk.value.byteLength
			if (length > limit) {
				cancel()
				return reject(413)
			}
			buffer.set(chunk.value, length - chunk.value.byteLength)
		}
		signal.throwIfAborted()
		if (declared !== null && length !== limit) return reject(400)
		value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(buffer.subarray(0, length)))
	} catch {
		return reject(signal.aborted ? 408 : 400)
	} finally {
		signal.removeEventListener('abort', cancel)
		reader.releaseLock()
	}

	return { value }
}

async function storeLog(request: Request, connection: string) {
	const body = await readJson(request, BODY_BYTES)
	if (body instanceof Response) return body
	const { value } = body
	if (
		!value ||
		typeof value !== 'object' ||
		Array.isArray(value) ||
		Object.keys(value).length !== 4
	)
		return reject(400)
	const { id, kind, version, content } = value as Record<string, unknown>
	if (
		typeof id !== 'string' ||
		!UUID_V4.test(id) ||
		(kind !== 'live' && kind !== 'saved') ||
		typeof version !== 'string' ||
		version.length > 32 ||
		!VERSION.test(version) ||
		typeof content !== 'string' ||
		!content ||
		/[\u0000\ud800-\udfff]/u.test(content)
	)
		return reject(400)
	if (Buffer.byteLength(content) > CONTENT_BYTES) return reject(413)
	const sql = database(request, connection)
	const [row] =
		await sql`SELECT modbridge.store_log(${id}::uuid, ${kind}::text, ${version}::text, ${redactLog(content)}::text) AS accepted`
	if (row?.accepted === false) return reject(429, 60)
	if (row?.accepted !== true) return reject(503)
	return Response.json({ id }, { headers: { 'Cache-Control': 'no-store' } })
}

async function expireLogs(request: Request, connection: string) {
	const body = await readJson(request, 4096)
	if (body instanceof Response) return body
	const parsed = parseTriggerDelivery({ headers: request.headers, body: body.value })
	if (!parsed.ok) return reject(parsed.error === 'invalid_body' ? 400 : 401)
	const { invocation } = parsed
	if (invocation.type !== 'schedule' || invocation.trigger.name !== 'expire-modbridge-logs')
		return reject(403)

	const sql = database(request, connection)
	await sql`SELECT modbridge.expire_logs()`
	return new Response(null, { status: 204, headers: { 'Cache-Control': 'no-store' } })
}

function database(request: Request, connection: string) {
	request.signal.throwIfAborted()
	return neon(connection, {
		fetchOptions: {
			signal: AbortSignal.any([request.signal, AbortSignal.timeout(10_000)]),
			redirect: 'error',
		},
	})
}

/** The worker bounds in-flight uploads. The database enforces the durable quota and deduplicates IDs. */
function limit(maxActive: number, perMinute: number) {
	let active = 0
	const admitted: number[] = []
	return async (handle: () => Promise<Response>) => {
		const now = Date.now()
		while (admitted.length && admitted[0] <= now - 60_000) admitted.shift()
		if (admitted.length >= perMinute)
			return reject(429, Math.ceil((admitted[0] + 60_000 - now) / 1000))
		if (active >= maxActive) return reject(429, 1)
		admitted.push(now)
		active++
		try {
			return await handle()
		} catch {
			return reject(503)
		} finally {
			active--
		}
	}
}

export function createLogsHandler() {
	const submit = limit(4, 20)
	const expire = limit(1, 6)
	async function fetch(request: Request): Promise<Response> {
		const url = new URL(request.url)
		if (url.pathname !== '/submit' && url.pathname !== '/expire') return reject(404)
		if (request.method !== 'POST') return reject(405)
		if (request.headers.has('origin')) return reject(403)
		const schedule = url.pathname === '/expire'
		if (schedule) {
			const id = request.headers.get('x-neon-trigger-invocation-id')
			if (!id || /[\s,]/.test(id)) return reject(401)
		} else if (request.headers.get('x-modbridge-client') !== 'launcher') return reject(403)
		if (url.search || url.hash || request.signal.aborted) return reject(400)
		const type = request.headers.get('content-type') ?? ''
		if (
			(!schedule &&
				!/^application\/json(?:\s*;\s*charset\s*=\s*(?:"utf-8"|utf-8))?$/i.test(type)) ||
			(request.headers.get('content-encoding') ?? 'identity').toLowerCase() !== 'identity'
		)
			return reject(415)

		const connection = process.env.LOGS_DATABASE_URL
		if (!connection) return reject(503)
		return schedule
			? expire(() => expireLogs(request, connection))
			: submit(() => storeLog(request, connection))
	}

	return { fetch }
}

export default createLogsHandler()
