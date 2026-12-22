package com.carriez.flutter_hbb

private const val VIEW = "android.intent.action.VIEW"

fun main() {
    val longestHost = "rustdesk://file-transfer/" + "a".repeat(253) + ":65535"
    val prefix = "rustdesk://"
    val accepted = listOf("rustdesk://", "rustdesk://192.0.2.1", longestHost, prefix + "a".repeat(512 - prefix.length))
    for (link in accepted) {
        check(externalLink(VIEW, link) == link) { "a link was changed or refused: $link" }
    }
    val refused = listOf(
        null to null,
        VIEW to null,
        null to "rustdesk://192.0.2.1",
        "android.intent.action.MAIN" to "rustdesk://192.0.2.1",
        "android.intent.action.RUN" to "rustdesk://192.0.2.1",
        VIEW to "",
        VIEW to "rustdesk:192.0.2.1",
        VIEW to " rustdesk://192.0.2.1",
        VIEW to "https://192.0.2.1",
        VIEW to "file:///data/local/tmp/bundle",
        VIEW to prefix + "a".repeat(513 - prefix.length),
    )
    for ((action, link) in refused) {
        check(externalLink(action, link) == null) { "accepted action=$action link=$link" }
    }
    println("ANDROID_EXTERNAL_LINK_TEST=pass accepted=${accepted.size} refused=${refused.size}")
}
