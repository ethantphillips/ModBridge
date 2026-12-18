import { resolvePublicHost, serverNetwork } from '../relay/server-status.js'

export interface ServerTarget {
	host: string
	port: number
}

const SRV_SUFFIXES = ['.exaroton.me', '.exaroton.com', '.exaroton.host', '.weblatte.io']

function validHostname(host: string) {
	return (
		host.length <= 253 &&
		/\.[a-z][a-z0-9-]*$/i.test(host) &&
		host.split('.').every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(label))
	)
}

function validPort(port: number) {
	return Number.isInteger(port) && port >= 1024 && port <= 65535
}

export function serverTarget(): ServerTarget | undefined {
	const host = process.env.GAMEPLAY_HOST
	const port = process.env.GAMEPLAY_PORT
	if (!host || !validHostname(host) || !port || !/^[1-9][0-9]{3,4}$/.test(port)) return
	if (!validPort(Number(port))) return
	return { host, port: Number(port) }
}

/** Re-read the provider's SRV record for each connection. Never use a client-supplied target. */
async function minecraftTarget(target: ServerTarget): Promise<ServerTarget> {
	if (target.port !== 25565) return target
	let records
	try {
		records = await serverNetwork.resolveSrv('_minecraft._tcp.' + target.host)
	} catch (error) {
		const code = (error as NodeJS.ErrnoException).code
		if (code === 'ENODATA' || code === 'ENOTFOUND') return target
		throw error
	}

	const record = records.sort((a, b) => a.priority - b.priority || b.weight - a.weight)[0]
	if (!record) return target
	const host = record.name.toLowerCase().replace(/\.$/, '')
	const allowed =
		host === target.host.toLowerCase() || SRV_SUFFIXES.some((suffix) => host.endsWith(suffix))
	if (!allowed || !validHostname(host) || !validPort(record.port))
		throw new Error('Invalid Minecraft service record')
	return { host, port: record.port }
}

export async function resolveGameplayServer(target: ServerTarget, signal: AbortSignal) {
	const { host, port } = await minecraftTarget(target)
	signal.throwIfAborted()
	const addresses = await resolvePublicHost(host)
	return { addresses, port }
}
