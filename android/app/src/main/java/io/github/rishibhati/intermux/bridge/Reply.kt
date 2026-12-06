package io.github.rishibhati.intermux.bridge

import org.json.JSONObject

/** The reply envelope shared with the engine: `{"ok":true,"result":..}` or `{"ok":false,"error":..,"code":..}`. */
object Reply {
    fun ok(result: Any? = JSONObject.NULL): String =
        JSONObject().put("ok", true).put("result", result ?: JSONObject.NULL).toString()

    fun error(code: String, message: String): String =
        JSONObject().put("ok", false).put("error", message).put("code", code).toString()

    const val ENGINE_MISSING = "engine_unavailable"
}
