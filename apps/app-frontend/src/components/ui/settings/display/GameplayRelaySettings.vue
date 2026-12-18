<script setup lang="ts">
import { CheckIcon, CopyIcon, KeyIcon, SpinnerIcon } from '@modrinth/assets'
import {
	Admonition,
	Button,
	commonMessages,
	defineMessages,
	InputFrame,
	Toggle,
	useVIntl,
} from '@modrinth/ui'
import { invoke } from '@tauri-apps/api/core'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'

import { copyToClipboard } from '@/helpers/utils.js'

interface GameplayStatus {
	enabled: boolean
	configured: boolean
	host: string | null
	port: number | null
	localPort: number | null
	exarotonServer: string | null
	exarotonEnabled: boolean
	activity: keyof typeof activityMessages
	error: string | null
}

const { formatMessage } = useVIntl()
const messages = defineMessages({
	title: {
		id: 'app.settings.gameplay-relay.title',
		defaultMessage: 'Neon gameplay relay',
	},
	description: {
		id: 'app.settings.gameplay-relay.description',
		defaultMessage:
			'This private test routes Minecraft traffic for your personal server through Neon. Usage charges may apply.',
	},
	compatibility: {
		id: 'app.settings.gameplay-relay.compatibility',
		defaultMessage:
			'In Minecraft Java Edition 26.4, enter the server hostname without a port. Keep ModBridge open. Changes apply on the next ping or join. Turning the relay off ends active relay sessions.',
	},
	server: {
		id: 'app.settings.gameplay-relay.server',
		defaultMessage: 'Personal server',
	},
	activity: {
		id: 'app.settings.gameplay-relay.activity',
		defaultMessage: 'Last activity',
	},
	unavailable: {
		id: 'app.settings.gameplay-relay.activity.unavailable',
		defaultMessage: 'Activity unavailable',
	},
	key: {
		id: 'app.settings.gameplay-relay.key',
		defaultMessage: 'Private relay key',
	},
	firstUse: {
		id: 'app.settings.gameplay-relay.first-use',
		defaultMessage:
			'Paste the key from your private text file, then turn on the relay. ModBridge saves the key for your Windows account.',
	},
	saved: {
		id: 'app.settings.gameplay-relay.saved',
		defaultMessage:
			'Leave this blank to use your saved key, or enter a replacement before turning on the relay.',
	},
	replace: {
		id: 'app.settings.gameplay-relay.replace',
		defaultMessage: 'Your key is saved. Enter a new key here to replace it.',
	},
	updateKey: {
		id: 'app.settings.gameplay-relay.update-key',
		defaultMessage: 'Update key',
	},
	directConnection: {
		id: 'app.settings.gameplay-relay.direct-connection',
		defaultMessage: 'Direct Connection',
	},
	manual: {
		id: 'app.settings.gameplay-relay.manual',
		defaultMessage:
			'If automatic routing is unavailable, paste this local address into Multiplayer → Direct Connection in Minecraft.',
	},
	copy: {
		id: 'app.settings.gameplay-relay.copy',
		defaultMessage: 'Copy address',
	},
	copied: {
		id: 'app.settings.gameplay-relay.copied',
		defaultMessage: 'Copied',
	},
	copyFailed: {
		id: 'app.settings.gameplay-relay.copy-failed',
		defaultMessage: 'Select the address and copy it manually.',
	},
	loadFailed: {
		id: 'app.settings.gameplay-relay.load-failed',
		defaultMessage: 'Could not read the relay settings.',
	},
	saveFailed: {
		id: 'app.settings.gameplay-relay.save-failed',
		defaultMessage: 'Could not change the relay settings. Check your private key and try again.',
	},
})

const activityMessages = defineMessages({
	idle: {
		id: 'app.settings.gameplay-relay.activity.idle',
		defaultMessage: 'Listening for Minecraft',
	},
	connecting: {
		id: 'app.settings.gameplay-relay.activity.connecting',
		defaultMessage: 'Contacting Neon',
	},
	starting: {
		id: 'app.settings.gameplay-relay.activity.starting',
		defaultMessage: 'Waiting for Exaroton to start the server',
	},
	startFailed: {
		id: 'app.settings.gameplay-relay.activity.start-failed',
		defaultMessage: 'Exaroton could not start the server',
	},
	waiting: {
		id: 'app.settings.gameplay-relay.activity.waiting',
		defaultMessage: 'Relay open, waiting for the game server',
	},
	responded: {
		id: 'app.settings.gameplay-relay.activity.responded',
		defaultMessage: 'Received data from the game server',
	},
	unreachable: {
		id: 'app.settings.gameplay-relay.activity.unreachable',
		defaultMessage: 'Could not connect to Neon',
	},
	noReply: {
		id: 'app.settings.gameplay-relay.activity.no-reply',
		defaultMessage: 'Relay opened, but the game server did not reply',
	},
})

const exarotonMessages = defineMessages({
	title: {
		id: 'app.settings.gameplay-relay.exaroton.title',
		defaultMessage: 'Exaroton automatic start',
	},
	native: {
		id: 'app.settings.gameplay-relay.exaroton.native',
		defaultMessage:
			'First try “Start when any player joins” in Exaroton. This built-in option needs no API token or relay key.',
	},
	fallback: {
		id: 'app.settings.gameplay-relay.exaroton.fallback',
		defaultMessage:
			'If that fails, enable the optional fallback on this device. ModBridge sends one start request only when you join the selected server through the relay. Server list pings never start it.',
	},
	charges: {
		id: 'app.settings.gameplay-relay.exaroton.charges',
		defaultMessage:
			'Exaroton bills you while the server runs. If Minecraft times out during startup, join again.',
	},
	credentials: {
		id: 'app.settings.gameplay-relay.exaroton.credentials',
		defaultMessage:
			'Paste your token only in the API token field below. ModBridge uses it on this device only to contact api.exaroton.com. You don’t need a token to receive a relay key.',
	},
	serverId: {
		id: 'app.settings.gameplay-relay.exaroton.server-id',
		defaultMessage: 'Exaroton server ID',
	},
	token: {
		id: 'app.settings.gameplay-relay.exaroton.token',
		defaultMessage: 'API token',
	},
	enabled: {
		id: 'app.settings.gameplay-relay.exaroton.enabled',
		defaultMessage: 'Fallback enabled for {server}',
	},
	enable: {
		id: 'app.settings.gameplay-relay.exaroton.enable',
		defaultMessage: 'Enable fallback',
	},
	remove: {
		id: 'app.settings.gameplay-relay.exaroton.remove',
		defaultMessage: 'Disable and remove credentials',
	},
	saveFailed: {
		id: 'app.settings.gameplay-relay.exaroton.save-failed',
		defaultMessage: 'Could not change Exaroton automatic start. Check your settings and try again.',
	},
})

const status = ref<GameplayStatus | null>(null)
const busy = ref(false)
const problem = ref('')
const keyInput = ref<HTMLInputElement | null>(null)
const hasKey = ref(false)
const keyUpdated = ref(false)
const exarotonOpen = ref(false)
const serverIdInput = ref<HTMLInputElement | null>(null)
const tokenInput = ref<HTMLInputElement | null>(null)
const hasCredentials = ref(false)
const exarotonChange = ref(false)
const showExarotonError = computed(() => exarotonOpen.value && exarotonChange.value && status.value?.configured)
const copyResult = ref<'copied' | 'failed' | null>(null)
const activityUnavailable = ref(false)
let poll: Promise<void> | null = null
let timer: ReturnType<typeof setInterval> | undefined

const serverAddress = computed(() => {
	const { host, port } = status.value ?? {}
	if (!host || !port) return null
	if (port === 25565) return host
	return host.includes(':') && !host.startsWith('[') ? `[${host}]:${port}` : `${host}:${port}`
})
const activity = computed(() =>
	status.value && !activityUnavailable.value
		? activityMessages[status.value.activity] ?? messages.unavailable
		: messages.unavailable,
)
const localAddress = computed(() =>
	status.value?.enabled && status.value.localPort ? `127.0.0.1:${status.value.localPort}` : null,
)

function checkKey() {
	hasKey.value = !!keyInput.value?.value.trim()
	keyUpdated.value = false
}

function clearKey() {
	if (keyInput.value) keyInput.value.value = ''
	checkKey()
}

function checkCredentials() {
	hasCredentials.value = !!serverIdInput.value?.value.trim() && !!tokenInput.value?.value.trim()
}

function clearCredentials() {
	if (serverIdInput.value) serverIdInput.value.value = ''
	if (tokenInput.value) tokenInput.value.value = ''
	hasCredentials.value = false
}

function toggleExaroton(event: Event) {
	exarotonOpen.value = (event.currentTarget as HTMLDetailsElement).open
	if (!exarotonOpen.value) clearCredentials()
}

async function loadStatus() {
	if (busy.value) return
	busy.value = true
	problem.value = ''
	try {
		status.value = await invoke<GameplayStatus>('gameplay_status')
	} catch {
		problem.value = formatMessage(messages.loadFailed)
	} finally {
		busy.value = false
	}
}

function refreshActivity() {
	if (document.hidden || !status.value?.enabled || busy.value || poll) return
	poll = invoke<GameplayStatus>('gameplay_status')
		.then((latest) => {
			if (busy.value) return
			status.value = latest
			activityUnavailable.value = false
		})
		.catch(() => {
			activityUnavailable.value = true
		})
		.finally(() => {
			poll = null
		})
}

async function updateSettings(save: () => Promise<GameplayStatus>) {
	busy.value = true
	problem.value = ''
	try {
		if (poll) await poll
		status.value = await save()
		activityUnavailable.value = false
	} catch {
		problem.value = formatMessage(exarotonChange.value ? exarotonMessages.saveFailed : messages.saveFailed)
	} finally {
		busy.value = false
	}
}

async function setRelay(enabled: boolean) {
	if (busy.value || !status.value) return
	const key = enabled ? keyInput.value?.value.trim() || null : null
	if (enabled && !status.value.configured && !key) return
	const replacing = status.value.enabled && enabled
	if (replacing && !key) return

	exarotonChange.value = false
	copyResult.value = null
	clearKey()
	await updateSettings(() => invoke<GameplayStatus>('set_gameplay_relay', { enabled, key }))
	keyUpdated.value = replacing && status.value.configured && !status.value.error && !problem.value
}

async function setExarotonStart(enable: boolean) {
	if (busy.value || !status.value?.configured) return
	const serverId = enable ? serverIdInput.value?.value.trim() || null : null
	const token = enable ? tokenInput.value?.value.trim() || null : null
	if (enable && (!serverId || !token)) return

	exarotonChange.value = true
	clearCredentials()
	await updateSettings(() => invoke<GameplayStatus>('set_exaroton_start', { serverId, token }))
}

async function copyAddress() {
	if (!localAddress.value) return
	try {
		await copyToClipboard(localAddress.value)
		copyResult.value = 'copied'
	} catch {
		copyResult.value = 'failed'
	}
}

onMounted(() => {
	void loadStatus()
	timer = setInterval(refreshActivity, 2000)
	document.addEventListener('visibilitychange', refreshActivity)
})
onBeforeUnmount(() => {
	clearInterval(timer)
	document.removeEventListener('visibilitychange', refreshActivity)
	clearKey()
	clearCredentials()
})
</script>

<template>
	<section aria-labelledby="gameplay-relay-title" :aria-busy="busy" class="flex flex-col gap-5">
		<div>
			<div class="flex items-center justify-between gap-4">
				<h2 id="gameplay-relay-title" class="m-0 text-xl font-semibold text-contrast">
					{{ formatMessage(messages.title) }}
				</h2>
				<div class="flex items-center gap-2">
					<SpinnerIcon v-if="busy" class="motion-safe:animate-spin" aria-hidden="true" />
					<Toggle
						id="gameplay-relay"
						:model-value="status?.enabled ?? false"
						:disabled="busy || !status || (!status.enabled && !status.configured && !hasKey)"
						aria-labelledby="gameplay-relay-title"
						aria-describedby="gameplay-relay-description"
						@update:model-value="setRelay"
					/>
				</div>
			</div>
			<p id="gameplay-relay-description" class="m-0 mt-2">
				{{ formatMessage(messages.description) }}
			</p>
			<p class="m-0 mt-2 text-secondary">{{ formatMessage(messages.compatibility) }}</p>
		</div>

		<Admonition v-if="!showExarotonError && (problem || status?.error)" type="warning" role="alert">
			{{ problem || status?.error }}
			<template v-if="!status" #actions>
				<Button :disabled="busy" @click="loadStatus">
					{{ formatMessage(commonMessages.retryButton) }}
				</Button>
			</template>
		</Admonition>

		<template v-if="status">
			<dl v-if="serverAddress || status.enabled" class="m-0 flex flex-col gap-2 rounded-xl bg-surface-3 p-3">
				<div v-if="serverAddress" class="flex flex-wrap items-center justify-between gap-2">
					<dt class="font-semibold text-contrast">{{ formatMessage(messages.server) }}</dt>
					<dd class="m-0 select-text break-all font-mono">{{ serverAddress }}</dd>
				</div>
				<div v-if="status.enabled" class="flex flex-wrap items-center justify-between gap-2 text-sm">
					<dt class="font-semibold">{{ formatMessage(messages.activity) }}</dt>
					<dd class="m-0" aria-live="polite">{{ formatMessage(activity) }}</dd>
				</div>
			</dl>

			<div>
				<label for="gameplay-relay-key" class="text-lg font-semibold text-contrast">
					{{ formatMessage(messages.key) }}
				</label>
				<p id="gameplay-relay-key-help" class="m-0 mt-1">
					{{ formatMessage(!status.configured ? messages.firstUse : status.enabled ? messages.replace : messages.saved) }}
				</p>
				<div class="mt-3 flex flex-wrap items-center gap-2">
					<InputFrame class="flex-1" :disabled="busy">
						<KeyIcon class="size-5 shrink-0 text-secondary" aria-hidden="true" />
						<input
							id="gameplay-relay-key"
							ref="keyInput"
							type="password"
							autocomplete="off"
							autocorrect="off"
							autocapitalize="none"
							:spellcheck="false"
							:disabled="busy"
							aria-describedby="gameplay-relay-key-help"
							class="w-full min-w-0 !border-0 !bg-transparent !p-0 text-primary !shadow-none focus:outline-none"
							@input="checkKey"
						/>
					</InputFrame>
					<Button
						v-if="status.enabled"
						:disabled="busy || !hasKey"
						@click="setRelay(true)"
					>
						<CheckIcon v-if="keyUpdated" />
						{{ formatMessage(keyUpdated ? commonMessages.savedLabel : messages.updateKey) }}
					</Button>
				</div>
			</div>

			<div v-if="localAddress" class="border-0 border-t border-solid border-divider pt-5">
				<h3 class="m-0 text-lg font-semibold text-contrast">
					{{ formatMessage(messages.directConnection) }}
				</h3>
				<p class="m-0 mt-1">{{ formatMessage(messages.manual) }}</p>
				<div class="mt-3 flex flex-wrap items-center gap-3" aria-live="polite">
					<code class="select-text rounded-lg bg-surface-3 px-3 py-2 text-contrast">{{ localAddress }}</code>
					<Button :disabled="busy" @click="copyAddress">
						<CheckIcon v-if="copyResult === 'copied'" />
						<CopyIcon v-else />
						{{ formatMessage(copyResult === 'copied' ? messages.copied : messages.copy) }}
					</Button>
					<span v-if="copyResult === 'failed'" class="text-sm">{{ formatMessage(messages.copyFailed) }}</span>
				</div>
			</div>

			<details
				v-if="status.configured"
				class="border-0 border-t border-solid border-divider pt-5"
				@toggle="toggleExaroton"
			>
				<summary class="cursor-pointer text-lg font-semibold text-contrast">
					{{ formatMessage(exarotonMessages.title) }}
				</summary>
				<div v-if="exarotonOpen" class="mt-3 flex flex-col items-start gap-3">
					<p class="m-0">{{ formatMessage(exarotonMessages.native) }}</p>
					<p class="m-0">{{ formatMessage(exarotonMessages.fallback) }}</p>
					<p class="m-0 text-sm text-secondary">{{ formatMessage(exarotonMessages.charges) }}</p>
					<Admonition v-if="showExarotonError && (problem || status.error)" type="warning" role="alert">
						{{ problem || status.error }}
					</Admonition>
					<template v-if="status.exarotonEnabled">
						<p class="m-0 break-all font-semibold text-contrast" role="status">
							{{ formatMessage(exarotonMessages.enabled, { server: status.exarotonServer ?? status.host ?? '' }) }}
						</p>
						<Button :disabled="busy" type="outlined" color="red" @click="setExarotonStart(false)">
							{{ formatMessage(exarotonMessages.remove) }}
						</Button>
					</template>
					<template v-else>
						<p id="exaroton-privacy" class="m-0 text-sm">
							{{ formatMessage(exarotonMessages.credentials) }}
						</p>
						<div class="grid w-full gap-3 sm:grid-cols-2">
							<label class="flex min-w-0 flex-col gap-1 font-semibold text-contrast">
								{{ formatMessage(exarotonMessages.serverId) }}
								<InputFrame :disabled="busy">
									<input
										ref="serverIdInput"
										type="text"
										autocomplete="off"
										autocapitalize="none"
										:spellcheck="false"
										:disabled="busy"
										class="w-full min-w-0 !border-0 !bg-transparent !p-0 text-primary !shadow-none focus:outline-none"
										@input="checkCredentials"
									/>
								</InputFrame>
							</label>
							<label class="flex min-w-0 flex-col gap-1 font-semibold text-contrast">
								{{ formatMessage(exarotonMessages.token) }}
								<InputFrame :disabled="busy">
									<input
										ref="tokenInput"
										type="password"
										autocomplete="off"
										autocorrect="off"
										autocapitalize="none"
										:spellcheck="false"
										:disabled="busy"
										aria-describedby="exaroton-privacy"
										class="w-full min-w-0 !border-0 !bg-transparent !p-0 text-primary !shadow-none focus:outline-none"
										@input="checkCredentials"
									/>
								</InputFrame>
							</label>
						</div>
						<Button
							type="colored"
							color="brand"
							:disabled="busy || !hasCredentials"
							@click="setExarotonStart(true)"
						>
							{{ formatMessage(exarotonMessages.enable) }}
						</Button>
					</template>
				</div>
			</details>
		</template>
	</section>
</template>
