package android.util

object Base64 {
    const val NO_WRAP = 2

    fun encodeToString(bytes: ByteArray, flags: Int): String {
        check(flags == NO_WRAP)
        return java.util.Base64.getEncoder().encodeToString(bytes)
    }

    fun decode(text: String, flags: Int): ByteArray {
        check(flags == NO_WRAP)
        return java.util.Base64.getDecoder().decode(text)
    }
}

object Log {
    val lines = mutableListOf<String>()

    fun i(tag: String, message: String, error: Throwable? = null) = e(tag, message, error)

    fun e(tag: String, message: String, error: Throwable? = null): Int {
        lines += "$tag: $message ${error ?: ""}"
        return 0
    }
}
