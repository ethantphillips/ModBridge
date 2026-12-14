<script setup lang="ts">
import { ref } from 'vue'

const props = defineProps<{ version: Promise<string> }>()
const runningVersion = ref('')

props.version
	.then((version) => {
		runningVersion.value = version
	})
	.catch(() => {
		console.warn('Could not read the running ModBridge version')
	})
</script>

<template>
	<span
		v-if="runningVersion"
		class="launcher-version pointer-events-none fixed select-none rounded-md px-1.5 py-0.5 text-xs font-medium tabular-nums text-secondary"
		:aria-label="`ModBridge v${runningVersion}`"
	>
		v{{ runningVersion }}
	</span>
</template>

<style scoped>
.launcher-version {
	right: 0.875rem;
	bottom: 0.5rem;
	z-index: 3;
	background-color: color-mix(in srgb, var(--surface-2) 94%, transparent);
}
</style>
