const header =
	/(\b(?:authorization|proxy-authorization|cookie|set-cookie|x-modbridge-token|x-api-key)\b["']?[ \t]*[:=])[^\r\n]+/gi
const argument =
	/(\b(?:(?:access|refresh|id|auth|client|api|session|minecraft|exaroton)[_-]?token|token|api[_-]?key|(?:client[_-]?)?secret|pass(?:word|wd)|setting user|session(?:[_-]?id)?|username|uuid|xuid|x-amz-signature)\b["']?(?:[ \t]*[:=,][ \t]*|[ \t]+))("(?:[^"\\\r\n]|\\[^\r\n])*"?|'(?:[^'\\\r\n]|\\[^\r\n])*'?|[^\s&;,\]}"']+)/gi
const webhook =
	/\bhttps?:\/\/(?:[\w.-]+\.)?discord(?:app)?\.com\/api\/(?:v\d+\/)?webhooks\/[^\s"'<>]+/gi
const token =
	/(?<![\w-])(?:eyJ[\w-]{4,}\.[\w-]+\.[\w-]+|(?:gh[pousr]_|github_pat_|mr[ap]_)[\w-]{12,})/g

/** Redact again at the storage boundary, keeping each replacement no longer than its input. */
export function redactLog(content: string) {
	return content
		.replace(header, '$1*')
		.replace(/(\b(?:Bearer|XBL3\.0)[ \t]+)[^\s"']+/gi, '$1*')
		.replace(argument, (_, key: string, value: string) => key + (value === '0' ? '0' : '*'))
		.replace(webhook, '*')
		.replace(/(\b(?:postgres(?:ql)?|https?|redis|mysql):\/\/)[^\s/@]+@/gi, '$1*@')
		.replace(token, '*')
		.replace(/([\\/](?:users|home)[\\/])[^\\/\r\n]+(?=[\\/])/gi, '$1*')
}
