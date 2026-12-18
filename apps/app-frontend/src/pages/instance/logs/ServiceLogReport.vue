<script setup lang="ts">
import { CheckIcon, CopyIcon, SendIcon, SpinnerIcon, XIcon } from '@modrinth/assets'
import { Button, commonMessages, defineMessages, useVIntl } from '@modrinth/ui'
import { invoke } from '@tauri-apps/api/core'
import { ref, watch } from 'vue'

import { copyToClipboard } from '@/helpers/utils.js'

const props = defineProps<{
	lines: { text: string }[]
	kind: 'live' | 'saved'
	disabled: boolean
}>()

const { formatMessage } = useVIntl()
const messages = defineMessages({
	send: {
		id: 'app.logs.service.send',
		defaultMessage: 'Send to ModBridge service',
	},
	disclosure: {
		id: 'app.logs.service.disclosure',
		defaultMessage:
			'ModBridge keeps the latest 1 MiB of the selected log for 14 days, including lines hidden by filters. Common sensitive values are redacted, but personal details may remain.',
	},
	sending: {
		id: 'app.logs.service.sending',
		defaultMessage: 'Sending log…',
	},
	failed: {
		id: 'app.logs.service.failed',
		defaultMessage: 'Could not send the log to ModBridge service. Check your connection and retry.',
	},
	sent: {
		id: 'app.logs.service.sent',
		defaultMessage: 'Log sent to ModBridge service',
	},
	truncated: {
		id: 'app.logs.service.truncated',
		defaultMessage: 'Only the latest 1 MiB was sent to ModBridge service.',
	},
	copy: {
		id: 'app.logs.service.copy',
		defaultMessage: 'Copy report ID',
	},
	copied: {
		id: 'app.logs.service.copied',
		defaultMessage: 'Report ID copied',
	},
	copyFailed: {
		id: 'app.logs.service.copy-failed',
		defaultMessage: 'Select the report ID and copy it manually.',
	},
})

interface Report {
	id: string
	truncated: boolean
}

const sending = ref(false)
const failed = ref(false)
const report = ref<Report | null>(null)
const copyResult = ref<'copied' | 'failed' | null>(null)

function reset() {
	report.value = null
	failed.value = false
	copyResult.value = null
}

watch(() => props.lines, reset)

async function send() {
	if (props.disabled || sending.value || report.value) return
	const { lines, kind } = props
	const content = lines.map((line) => line.text).join('\n')
	if (!content.trim()) return

	sending.value = true
	failed.value = false
	try {
		const result = await invoke<Report>('send_service_log', { content, kind })
		if (props.lines === lines) report.value = result
	} catch {
		if (props.lines === lines) failed.value = true
	} finally {
		sending.value = false
	}
}

async function copyId() {
	const selected = report.value
	if (!selected) return
	try {
		await copyToClipboard(selected.id)
		if (report.value === selected) copyResult.value = 'copied'
	} catch {
		if (report.value === selected) copyResult.value = 'failed'
	}
}
</script>

<template>
	<div class="flex flex-wrap items-center gap-3 rounded-xl bg-surface-3 p-3 text-sm">
		<div class="min-w-0 flex-1 basis-64" role="status">
			<template v-if="report">
				<div class="flex items-center gap-1 font-semibold text-contrast">
					<CheckIcon class="size-4 shrink-0 text-green" aria-hidden="true" />
					{{ formatMessage(report.truncated ? messages.truncated : messages.sent) }}
				</div>
				<code class="select-text break-all">{{ report.id }}</code>
				<p v-if="copyResult === 'failed'" class="m-0 text-red">
					{{ formatMessage(messages.copyFailed) }}
				</p>
			</template>
			<template v-else>
				<p v-if="failed" class="m-0 mb-1 font-semibold text-red">
					{{ formatMessage(messages.failed) }}
				</p>
				<p id="service-log-disclosure" class="m-0 text-secondary">
					{{ formatMessage(messages.disclosure) }}
				</p>
			</template>
		</div>
		<div v-if="report" class="flex items-center gap-2">
			<Button @click="copyId">
				<CheckIcon v-if="copyResult === 'copied'" aria-hidden="true" />
				<CopyIcon v-else aria-hidden="true" />
				{{ formatMessage(copyResult === 'copied' ? messages.copied : messages.copy) }}
			</Button>
			<Button type="quiet" :aria-label="formatMessage(commonMessages.closeButton)" @click="reset">
				<XIcon aria-hidden="true" />
			</Button>
		</div>
		<Button
			v-else
			type="colored"
			color="brand"
			aria-describedby="service-log-disclosure"
			:loading="sending"
			:disabled="disabled || sending"
			@click="send"
		>
			<SpinnerIcon v-if="sending" class="motion-safe:animate-spin" aria-hidden="true" />
			<SendIcon v-else aria-hidden="true" />
			{{ formatMessage(sending ? messages.sending : failed ? commonMessages.retryButton : messages.send) }}
		</Button>
	</div>
</template>
