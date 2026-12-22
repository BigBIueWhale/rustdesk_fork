// Stands in for the part of Android that MobileAtRestStorageKey uses, so that StorageKeyTest needs no phone.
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
        private val changes = mutableMapOf<String, String>()

        fun putString(key: String, value: String) = apply { changes[key] = value }

        /** Like Android, this changes what the running program reads even when the file cannot be written. */
        fun commit(): Boolean {
            stored = stored + changes
            return !full
        }
    }
}
