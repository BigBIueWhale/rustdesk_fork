// Stands in for the part of Android that uses the key store, so that its tests need no phone.
package android.content

class Context {
    val preferences = SharedPreferences()
    val applicationContext get() = this

    fun getSharedPreferences(name: String, mode: Int): SharedPreferences {
        check(name.isNotEmpty() && mode == MODE_PRIVATE)
        return preferences
    }

    companion object {
        const val MODE_PRIVATE = 0
    }
}

class SharedPreferences {
    var stored = mapOf<String, String>()
    var full = false

    fun getString(key: String, otherwise: String?) = stored[key] ?: otherwise

    fun edit() = Editor()

    inner class Editor {
        private val changes = mutableMapOf<String, String?>()

        fun putString(key: String, value: String) = apply { changes[key] = value }

        fun remove(key: String) = apply { changes[key] = null }

        /** Like Android, this changes what the running program reads even when the file cannot be written. */
        fun commit(): Boolean {
            stored = (stored + changes).mapNotNull { (key, value) -> value?.let { key to it } }.toMap()
            return !full
        }
    }
}
