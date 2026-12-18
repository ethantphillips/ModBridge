import { defineConfig } from '@neon/config/v1'

export default defineConfig({
	functions: {
		relay: {
			name: 'ModBridge Relay',
			source: './src/relay/index.ts',
		},
		gameplay: {
			name: 'ModBridge Gameplay',
			source: './src/gameplay/index.ts',
		},
		updates: {
			name: 'ModBridge Updates',
			source: './src/updates/index.ts',
		},
	},
})
