import { neonConfig } from '@neondatabase/serverless'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { createLogsHandler } from '../src/logs/index.js'
import { redactLog } from '../src/logs/redact.js'

const submit = 'https://logs.example/submit'
const example = {
	id: '03cff481-1544-4a4d-9143-876543210abc',
	kind: 'live',
	version: '1.1.0',
	content: 'Launched Minecraft',
}
const headers = { 'Content-Type': 'application/json', 'x-modbridge-client': 'launcher' }
const originalFetch = neonConfig.fetchFunction
const database = vi.fn<typeof fetch>()
let handler: ReturnType<typeof createLogsHandler>

function response(accepted: boolean) {
	return Response.json({
		rows: [[accepted ? 't' : 'f']],
		fields: [{ name: 'accepted', dataTypeID: 16 }],
	})
}

function request(body: BodyInit | null, extra: Record<string, string> = {}, signal?: AbortSignal) {
	const init = { method: 'POST', headers: { ...headers, ...extra }, body, signal, duplex: 'half' }
	return handler.fetch(new Request(submit, init))
}

function post(fields = {}, extra = {}) {
	return request(JSON.stringify({ ...example, ...fields }), extra)
}

function query(index = 0) {
	return JSON.parse(database.mock.calls[index][1]?.body as string) as {
		query: string
		params: string[]
	}
}

beforeEach(() => {
	vi.stubEnv('LOGS_DATABASE_URL', 'postgresql://test:test@db.example.test/test')
	vi.stubGlobal('fetch', database)
	neonConfig.fetchFunction = database
	database.mockImplementation(async () => response(true))
	handler = createLogsHandler()
})

afterEach(() => {
	neonConfig.fetchFunction = originalFetch
	database.mockReset()
	vi.unstubAllGlobals()
	vi.unstubAllEnvs()
	vi.restoreAllMocks()
	vi.useRealTimers()
})

describe('Write-only Minecraft logs', () => {
	it.each(['live', 'saved'])(
		'sends one parameterized %s submission and only returns its ID',
		async (kind) => {
			const content = "Critical ' ; SELECT 2 --\n☃"
			const result = await post(
				{ kind, content },
				{ 'Content-Type': 'application/json; charset=UTF-8' },
			)
			expect(result.status).toBe(200)
			expect(result.headers.get('Cache-Control')).toBe('no-store')
			expect(await result.json()).toEqual({ id: example.id })
			expect(database).toHaveBeenCalledOnce()
			expect(query().query).toBe(
				'SELECT modbridge.store_log($1::uuid, $2::text, $3::text, $4::text) AS accepted',
			)
			expect(query().params).toEqual([example.id, kind, example.version, content])
			expect(database.mock.calls[0][1]?.redirect).toBe('error')
			expect(database.mock.calls[0][1]?.signal).toBeInstanceOf(AbortSignal)
		},
	)

	it('preserves the client ID across a retry even on a fresh worker', async () => {
		database.mockRejectedValueOnce(new Error('Response lost after acceptance'))
		expect((await post()).status).toBe(503)
		handler = createLogsHandler()
		expect(await (await post()).json()).toEqual({ id: example.id })
		expect(query(0)).toEqual(query(1))
	})

	it('only exposes POST /submit with no query string', async () => {
		for (const path of [submit, submit + '/' + example.id, 'https://logs.example/']) {
			const result = await handler.fetch(new Request(path, { headers }))
			expect([404, 405]).toContain(result.status)
			expect(await result.text()).toBe('')
		}
		const init = { method: 'POST', headers, body: JSON.stringify(example) }
		expect((await handler.fetch(new Request(submit + '?debug=1', init))).status).toBe(400)
		expect((await handler.fetch(new Request(submit + '/read', init))).status).toBe(404)
		expect(database).not.toHaveBeenCalled()
	})

	it('rejects browser requests, missing client identification or unsupported content', async () => {
		for (const Origin of ['', 'null', 'https://example.test'])
			expect((await post({}, { Origin })).status).toBe(403)
		expect((await post({}, { 'x-modbridge-client': 'other' })).status).toBe(403)
		expect((await handler.fetch(new Request(submit, { method: 'POST' }))).status).toBe(403)
		expect((await post({}, { 'Content-Type': 'text/plain' })).status).toBe(415)
		expect((await post({}, { 'Content-Encoding': 'gzip' })).status).toBe(415)
		expect(database).not.toHaveBeenCalled()
	})

	it('fails closed with no configured database', async () => {
		vi.stubEnv('LOGS_DATABASE_URL', '')
		expect((await post()).status).toBe(503)
		expect(database).not.toHaveBeenCalled()
	})

	it('distinguishes server-wide quota from malformed database replies without exposing internals', async () => {
		database.mockResolvedValueOnce(response(false))
		const limited = await post()
		expect(limited.status).toBe(429)
		expect(limited.headers.get('Retry-After')).toBe('60')
		expect(await limited.text()).toBe('')
		database.mockResolvedValueOnce(Response.json({ rows: [], fields: [] }))
		database.mockRejectedValueOnce(new Error('Synthetic database failure'))
		for (let i = 0; i < 2; i++) {
			const result = await post()
			expect(result.status).toBe(503)
			expect(await result.text()).toBe('')
		}
	})

	it('accepts stable and numeric prerelease versions up to 32 characters', async () => {
		for (const version of [
			'0.0.0',
			'2.12.3',
			'1.2.0-0',
			'12.34.56-789',
			'1.0.0-' + '1'.repeat(26),
		]) {
			expect((await post({ version })).status).toBe(200)
			expect(query(database.mock.calls.length - 1).params[2]).toBe(version)
		}
	})

	it('rejects malformed or oversized launcher versions', async () => {
		for (const version of [
			1,
			'1.0',
			'v1.2.3',
			'1.2.3.4',
			'1.02.3',
			'1.2.3-rc',
			'1.2.3+build',
			'1.2.3-01',
			'1.0.0-' + '1'.repeat(27),
		]) {
			expect((await post({ version })).status).toBe(400)
		}
		expect(database).not.toHaveBeenCalled()
	})

	it('rejects invalid IDs, metadata and text before storage', async () => {
		for (const overrides of [
			{ id: 'bad' },
			{ id: example.id.replace('-4', '-5') },
			{ id: example.id.replace('-9', '-e') },
			{ kind: 'remote' },
			{ kind: undefined },
			{ version: undefined },
			{ content: null },
			{ content: '' },
			{ content: ['unexpected'] },
			{ content: 'nul\0character' },
			{ content: '\ud800' },
			{ extra: 'field' },
		])
			expect((await post(overrides)).status).toBe(400)
		for (const body of [null, '[', '[]', 'null', new Uint8Array([0xc3, 0x28])])
			expect((await request(body)).status).toBe(400)
		expect(database).not.toHaveBeenCalled()
	})

	it('enforces the decoded UTF-8 byte limit and permits JSON escaping overhead', async () => {
		const content = '🎮'.repeat(262_144)
		expect((await post({ content })).status).toBe(200)
		expect(Buffer.byteLength(query().params[3])).toBe(1_048_576)
		expect((await post({ content: content + 'x' })).status).toBe(413)
		expect((await post({ content: '\n'.repeat(1_048_576) })).status).toBe(200)
		expect((await post({ content: 'x' })).status).toBe(200)
		expect(database).toHaveBeenCalledTimes(3)
	})

	it('bounds declared, inaccurate and chunked body lengths before JSON parsing', async () => {
		const body = JSON.stringify(example)
		expect((await request(body, { 'Content-Length': 'invalid' })).status).toBe(400)
		expect((await request(body, { 'Content-Length': '7000000' })).status).toBe(413)
		expect((await request(body, { 'Content-Length': '2' })).status).toBe(413)
		expect((await request(body, { 'Content-Length': '1024' })).status).toBe(400)
		const cancel = vi.fn()
		const stream = new ReadableStream({
			start(controller) {
				controller.enqueue(new Uint8Array(6_291_456))
				controller.enqueue(new Uint8Array(2048))
			},
			cancel,
		})
		expect((await request(stream)).status).toBe(413)
		expect(cancel).toHaveBeenCalledOnce()
		expect(database).not.toHaveBeenCalled()
	})

	it('limits incomplete concurrent uploads and releases slots on abort', async () => {
		const controller = new AbortController()
		const pending = Array.from({ length: 4 }, () =>
			request(new ReadableStream(), {}, controller.signal),
		)
		const blocked = await post()
		expect(blocked.status).toBe(429)
		expect(blocked.headers.get('Retry-After')).toBe('1')
		controller.abort()
		for (const result of await Promise.all(pending)) expect(result.status).toBe(408)
		expect(database).not.toHaveBeenCalled()
		expect((await post()).status).toBe(200)
	})

	it('limits admissions per worker regardless of forwarded addresses, then recovers', async () => {
		vi.useFakeTimers({ toFake: ['Date'] })
		for (let i = 0; i < 20; i++) {
			expect((await post({}, { 'X-Forwarded-For': '192.0.2.' + i })).status).toBe(200)
		}
		const result = await post()
		expect(result.status).toBe(429)
		expect(result.headers.get('Retry-After')).toBe('60')
		expect(database).toHaveBeenCalledTimes(20)
		vi.setSystemTime(Date.now() + 60_000)
		expect((await post()).status).toBe(200)
	})
})

describe('Redaction before storage', () => {
	it('never includes secret fields in the submitted SQL parameters', async () => {
		const sample = [
			'Authorization: Bearer SENTINEL',
			'Cookie: SID=SENTINEL; private=SENTINEL',
			'--accessToken SENTINEL --username SENTINEL --uuid SENTINEL',
			'Program args [--accessToken, SENTINEL, --xuid, SENTINEL]',
			'{"refresh_token":"SENTINEL","client_secret":"SENTINEL"}',
			'--password="SENTINEL plus spaces"',
			'Bearer SENTINEL',
			'token: Bearer SENTINEL',
			'Setting user: SENTINEL',
			'XBL3.0 x=hash;SENTINEL',
			'https://discord.com/api/webhooks/12345/SENTINEL',
			'postgresql://user:SENTINEL@example.test',
			'https://example.test/api?api_key=SENTINEL&token=SENTINEL',
			'C:\\Users\\SENTINEL\\Minecraft /home/SENTINEL/mods',
			'eyJheader.SENTINEL.signature',
			'mrp_SENTINEL01234567 ghp_SENTINEL01234567',
			'Normal log line',
		].join('\n')
		expect((await post({ content: sample })).status).toBe(200)
		const content = query().params[3]
		expect(content.includes('SENTINEL')).toBe(false)
		expect(content.endsWith('Normal log line')).toBe(true)
		expect(Buffer.byteLength(content)).toBeLessThanOrEqual(Buffer.byteLength(sample))
	})

	it('preserves ordinary diagnostics and offline placeholders', () => {
		const plain = '[20:00:01] --accessToken 0 Minecraft 1.20.1 loaded 100 chunks'
		expect(redactLog(plain)).toBe(plain)
	})
})

describe('Scheduled log expiration', () => {
	const id = 'invocation-id'
	const trigger = { id: 'trigger-id', type: 'schedule', name: 'expire-modbridge-logs' }
	const payload = {
		version: 1,
		invocation_id: id,
		trigger,
		data: { scheduled_at: '2026-12-10T03:17:00Z' },
	}
	const url = 'https://logs.example/expire'

	function expire(body: unknown = payload, invocation: string | null = id, extra = {}) {
		return handler.fetch(
			new Request(url, {
				method: 'POST',
				headers: {
					'Content-Type': 'application/json',
					...(invocation === null ? {} : { 'x-neon-trigger-invocation-id': invocation }),
					...extra,
				},
				body: JSON.stringify(body),
			}),
		)
	}

	it('expires logs using only the database clock and gives no count or content', async () => {
		const result = await expire()
		expect(result.status).toBe(204)
		expect(await result.text()).toBe('')
		expect(database).toHaveBeenCalledOnce()
		expect(query().query).toBe('SELECT modbridge.expire_logs()')
		expect(query().params).toEqual([])
	})

	it('requires a matching invocation header and a well-formed payload', async () => {
		expect((await handler.fetch(new Request(url))).status).toBe(405)
		for (const invocation of [null, '', 'wrong', 'two, ids']) {
			expect((await expire(payload, invocation)).status).toBe(401)
		}
		expect((await expire(payload, id, { Origin: 'null' })).status).toBe(403)
		expect((await expire(example)).status).toBe(400)
		expect((await expire({ ...payload, data: {} })).status).toBe(400)
		expect((await expire({ ...payload, padding: 'x'.repeat(4096) })).status).toBe(413)
		expect(database).not.toHaveBeenCalled()
	})

	it('ignores other schedules and storage deliveries', async () => {
		expect((await expire({ ...payload, trigger: { ...trigger, name: 'other' } })).status).toBe(403)
		const delivery = {
			...payload,
			trigger: { ...trigger, type: 'storage_object_created' },
			data: { bucket_name: 'bucket', object_key: 'key' },
		}
		expect((await expire(delivery)).status).toBe(403)
		expect(database).not.toHaveBeenCalled()
	})

	it('converts database failures to an empty retryable response', async () => {
		database.mockRejectedValueOnce(new Error('Synthetic SQL failure'))
		const result = await expire()
		expect(result.status).toBe(503)
		expect(await result.text()).toBe('')
		expect((await expire()).status).toBe(204)
	})

	it('keeps expiry capacity independent of upload limits', async () => {
		for (let i = 0; i < 20; i++) await post()
		expect((await post()).status).toBe(429)
		expect((await expire()).status).toBe(204)
	})
})
