package com.bydel.client

import java.io.IOException
import java.net.HttpURLConnection
import java.net.URI

/** HTTP methods used by the Bydel public API v1. */
enum class HttpMethod(val wireValue: String) {
    GET("GET"),
    POST("POST"),
}

/** An outgoing HTTP request executed by a [BydelHttpClient]. */
data class BydelHttpRequest(
    val method: HttpMethod,
    val url: String,
    val headers: Map<String, String> = emptyMap(),
    val body: String? = null,
) {
    /** Leaves out [body]: it can hold an email address and the `signup_token`, and apps log requests. */
    override fun toString(): String = "BydelHttpRequest(method=$method, url=$url)"
}

/**
 * An HTTP response returned by a [BydelHttpClient].
 *
 * Non-2xx HTTP statuses MUST be returned as [BydelHttpResponse] values so the
 * client can apply its permanent vs. retryable error rules.
 */
data class BydelHttpResponse(
    val status: Int,
    val headers: Map<String, String> = emptyMap(),
    val bodyText: String = "",
) {
    /** Look up a header value case-insensitively. */
    fun header(name: String): String? {
        headers[name]?.let { return it }
        return headers.entries.firstOrNull { it.key.equals(name, ignoreCase = true) }?.value
    }

    val isSuccess: Boolean
        get() = status in 200..299

    /** Leaves out [bodyText]: it can hold the `signup_token`, and apps log responses. */
    override fun toString(): String = "BydelHttpResponse(status=$status)"
}

/** Transport-level failure (DNS, connection failure, timeout, invalid response). */
class BydelHttpException(message: String, cause: Throwable? = null) : RuntimeException(message, cause)

/**
 * Synchronous HTTP transport interface.
 *
 * Return every HTTP status (including 4xx and 5xx) as a [BydelHttpResponse] and
 * throw [BydelHttpException] (or any `IOException`) only for transport failures.
 */
fun interface BydelHttpClient {
    @Throws(BydelHttpException::class)
    fun execute(request: BydelHttpRequest): BydelHttpResponse
}

/**
 * Default zero-dependency HTTP transport backed by [HttpURLConnection], which is
 * built into both the JVM and Android.
 */
class HttpUrlConnectionClient(
    private val connectTimeoutMs: Int = 15_000,
    private val readTimeoutMs: Int = 30_000,
) : BydelHttpClient {

    override fun execute(request: BydelHttpRequest): BydelHttpResponse {
        val connection = try {
            URI.create(request.url).toURL().openConnection() as HttpURLConnection
        } catch (err: Exception) {
            throw BydelHttpException("Invalid URL or connection error: ${err.message}", err)
        }

        return try {
            connection.requestMethod = request.method.wireValue
            connection.connectTimeout = connectTimeoutMs
            connection.readTimeout = readTimeoutMs
            connection.useCaches = false
            // A sign-up goes to no other host than the one the app was built with.
            connection.instanceFollowRedirects = request.method == HttpMethod.GET

            for ((name, value) in request.headers) {
                connection.setRequestProperty(name, value)
            }

            if (request.body != null) {
                connection.doOutput = true
                val bytes = request.body.toByteArray(Charsets.UTF_8)
                connection.setFixedLengthStreamingMode(bytes.size)
                connection.outputStream.use { out ->
                    out.write(bytes)
                    out.flush()
                }
            }

            val status = connection.responseCode
            if (status < 100) {
                throw BydelHttpException("Invalid HTTP response status: $status")
            }

            val responseHeaders = LinkedHashMap<String, String>()
            for ((key, values) in connection.headerFields) {
                if (key != null && !values.isNullOrEmpty()) {
                    responseHeaders[key] = values.joinToString(", ")
                }
            }

            val bodyText = if (status == 204 || status == 304) {
                ""
            } else {
                val stream = if (status >= 400) {
                    connection.errorStream ?: runCatching { connection.inputStream }.getOrNull()
                } else {
                    runCatching { connection.inputStream }.getOrNull()
                }
                stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() } ?: ""
            }

            BydelHttpResponse(
                status = status,
                headers = responseHeaders,
                bodyText = bodyText,
            )
        } catch (err: BydelHttpException) {
            throw err
        } catch (err: IOException) {
            throw BydelHttpException(err.message ?: "network_error", err)
        } catch (err: Exception) {
            throw BydelHttpException(err.message ?: "network_error", err)
        } finally {
            connection.disconnect()
        }
    }
}
