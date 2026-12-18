import { defineConfig } from '@neon/config/v1'

export default defineConfig({
	triggers: {
		'expire-modbridge-logs': {
			type: 'schedule',
			function: 'logs',
			functionPath: '/expire',
			cron: '17 3 * * *',
		},
	},
	functions: {
		relay: {
			name: 'ModBridge Relay',
			source: './src/relay/index.ts',
		},
		gameplay: {
			name: 'ModBridge Gameplay',
			source: './src/gameplay/index.ts',
		},
		logs: {
			name: 'ModBridge Logs',
			source: './src/logs/index.ts',
		},
		updates: {
			name: 'ModBridge Updates',
			source: './src/updates/index.ts',
		},
	},
})
