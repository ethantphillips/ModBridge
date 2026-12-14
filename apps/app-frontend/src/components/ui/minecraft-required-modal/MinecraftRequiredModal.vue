<template>
	<NewModal ref="modal" :header="formatMessage(messages.header)" max-width="440px">
		<Suspense>
			<AccountsCard profile-prompt @change="profileSelected" />
			<template #fallback>
				<SpinnerIcon class="mx-auto animate-spin" />
			</template>
		</Suspense>
	</NewModal>
</template>

<script setup lang="ts">
import { SpinnerIcon } from '@modrinth/assets'
import { defineMessages, NewModal, useVIntl } from '@modrinth/ui'
import { ref } from 'vue'

import AccountsCard from '@/components/ui/AccountsCard.vue'

const { formatMessage } = useVIntl()
const emit = defineEmits<{ selected: [] }>()
const messages = defineMessages({
	header: {
		id: 'offline-profile-required.header',
		defaultMessage: 'Offline profile required',
	},
})

const modal = ref<InstanceType<typeof NewModal>>()

function show() {
	modal.value?.show()
}

function profileSelected() {
	emit('selected')
	modal.value?.hide()
}

defineExpose({ show })
</script>
