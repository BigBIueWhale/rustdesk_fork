package com.carriez.flutter_hbb

// Every link to a valid address fits: a host name has at most 253 characters (R-G2).
private const val MAX_LINK_LENGTH = 512

/**
 * The `rustdesk://` link in an Intent from another app, or null if it carries none. Dart validates
 * the link and asks the person before anything connects (R-X6).
 */
internal fun externalLink(action: String?, data: String?): String? =
    data?.takeIf {
        action == "android.intent.action.VIEW" &&
            it.length <= MAX_LINK_LENGTH &&
            it.startsWith("rustdesk://")
    }
