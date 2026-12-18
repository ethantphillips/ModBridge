import type { ServerTarget } from './server.js'

const FORGE_SUFFIXES = ['', '\0FML\0', '\0FML2\0', '\0FML3\0', '\0FML4\0']
const MAX_HANDSHAKE_BYTES = 512

function varInt(bytes: Buffer, offset: number, limit: number) {
	let value = 0
	for (let i = 0; i < limit; i++) {
		if (offset === bytes.length) return
		const byte = bytes[offset++]
		if (i === 4 && byte > 0x0f) throw new Error('Invalid VarInt')
		value |= (byte & 0x7f) << (i * 7)
		if (!(byte & 0x80)) return { value, offset }
	}
	throw new Error('Invalid VarInt')
}

/** Inspect only the first packet. Keep the original bytes, including Forge markers, for forwarding. */
export class Handshake {
	private readonly prefix = Buffer.alloc(MAX_HANDSHAKE_BYTES + 3)
	private size = 0

	constructor(private readonly target: ServerTarget) {}

	read(chunk: Buffer): 'pending' | 'valid' | 'invalid' {
		this.size += chunk.copy(this.prefix, this.size)
		const bytes = this.prefix.subarray(0, this.size)
		try {
			const length = varInt(bytes, 0, 3)
			if (!length) return 'pending'
			if (length.value < 7 || length.value > MAX_HANDSHAKE_BYTES) return 'invalid'
			const end = length.offset + length.value
			if (bytes.length < end) return 'pending'

			const packet = bytes.subarray(length.offset, end)
			if (packet[0] !== 0) return 'invalid'
			const protocol = varInt(packet, 1, 5)
			if (!protocol) return 'invalid'
			const hostSize = varInt(packet, protocol.offset, 2)
			if (!hostSize || hostSize.value > 255) return 'invalid'
			const portOffset = hostSize.offset + hostSize.value
			if (portOffset + 3 !== packet.length) return 'invalid'
			const host = packet.toString('utf8', hostSize.offset, portOffset)
			if (!FORGE_SUFFIXES.some((suffix) => host === this.target.host + suffix)) return 'invalid'
			const port = packet.readUInt16BE(portOffset)
			if (port !== this.target.port && port !== 25565) return 'invalid'
			const state = packet[portOffset + 2]
			return state === 1 || state === 2 ? 'valid' : 'invalid'
		} catch {
			return 'invalid'
		}
	}
}
