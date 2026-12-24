package io.github.rishibhati.intermux.news

import com.bydel.client.BydelStorage
import org.json.JSONObject

/** Something the user asked for that has not finished yet. */
sealed class Unfinished {
    data class SignUp(val email: String, val name: String) : Unfinished()

    data object Cancel : Unfinished()
}

/**
 * Keeps the last [Unfinished] wish on the phone from the moment of the tap until it is done, so
 * closing the app halfway loses neither a sign-up nor its cancellation. The storage must have
 * written when `set` returns. Used from the main thread and the newsletter's own.
 */
class UnfinishedStore(private val storage: BydelStorage) {
    @Synchronized
    fun get(): Unfinished? {
        val saved = try { JSONObject(storage.get().orEmpty()) } catch (e: Exception) { return null }
        return when (saved.optString("do")) {
            "subscribe" -> Unfinished.SignUp(saved.optString("email"), saved.optString("name"))
            "cancel" -> Unfinished.Cancel
            else -> null
        }
    }

    /** Replaces the one before: a cancel ends a waiting sign-up. */
    @Synchronized
    fun save(wish: Unfinished) = storage.set(when (wish) {
        is Unfinished.SignUp -> JSONObject().put("do", "subscribe").put("email", wish.email).put("name", wish.name)
        Unfinished.Cancel -> JSONObject().put("do", "cancel")
    }.toString())

    /** Forgets [wish], address included, unless the user has asked for something else since. */
    @Synchronized
    fun finish(wish: Unfinished) {
        if (get() == wish) storage.set("")
    }
}
