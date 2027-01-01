package dev.robi.link.island

import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs

object LrclibClient {
    private const val API_GET = "https://lrclib.net/api/get"
    private const val API_SEARCH = "https://lrclib.net/api/search"
    private const val CONNECT_TIMEOUT_MS = 5_000
    private const val READ_TIMEOUT_MS = 8_000
    private const val MAX_BODY_BYTES = 256 * 1024
    private const val MAX_DURATION_DIFF_MS = 20_000L

    fun fetchLyrics(
        rawArtist: String,
        rawTitle: String,
        durationMs: Long,
        cancelled: AtomicBoolean,
    ): CachedLyrics? {
        val artist = LrcParser.sanitizeArtist(rawArtist)
        val title = LrcParser.sanitizeTitle(rawTitle)
        if (artist.isEmpty() && title.isEmpty()) return null

        val durSecs = (durationMs / 1000L).coerceAtLeast(0L)
        if (artist.isNotEmpty() && title.isNotEmpty()) {
            val url = buildString {
                append(API_GET)
                append("?artist_name=").append(enc(artist))
                append("&track_name=").append(enc(title))
                if (durSecs > 0L) append("&duration=").append(durSecs)
            }
            httpGet(url, cancelled)?.let { body ->
                parseSingleResult(body)?.let { return it }
            }
        }

        if (cancelled.get()) return null
        val coreTitle = LrcParser.stripVersionTags(title)
        val primaryArtist = LrcParser.extractPrimaryArtist(artist)
        val searchUrl = buildString {
            append(API_SEARCH)
            append("?track_name=").append(enc(coreTitle))
            if (primaryArtist.isNotEmpty()) {
                append("&artist_name=").append(enc(primaryArtist))
            }
        }
        val searchBody = httpGet(searchUrl, cancelled) ?: return null
        return parseSearchBest(searchBody, coreTitle, durationMs)
    }

    private fun enc(value: String): String = URLEncoder.encode(value, "UTF-8")

    private fun httpGet(urlStr: String, cancelled: AtomicBoolean): String? {
        if (cancelled.get()) return null
        var conn: HttpURLConnection? = null
        return try {
            conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = READ_TIMEOUT_MS
                setRequestProperty("User-Agent", "RobiLink-Android/0.5.0")
            }
            if (conn.responseCode != 200) return null
            val out = ByteArrayOutputStream()
            val buf = ByteArray(8_192)
            conn.inputStream.use { inp ->
                while (!cancelled.get()) {
                    val n = inp.read(buf)
                    if (n <= 0) break
                    if (out.size() + n > MAX_BODY_BYTES) return null
                    out.write(buf, 0, n)
                }
            }
            if (cancelled.get()) null else out.toString("UTF-8")
        } catch (_: Exception) {
            null
        } finally {
            conn?.disconnect()
        }
    }

    private fun parseSingleResult(json: String): CachedLyrics? {
        val synced = extractJsonString(json, "syncedLyrics")
        if (!synced.isNullOrBlank()) {
            val lines = LrcParser.parseLrc(synced)
            if (lines.isNotEmpty()) return CachedLyrics.Synced(lines)
        }
        val plain = extractJsonString(json, "plainLyrics")
        if (!plain.isNullOrBlank()) return CachedLyrics.Plain(plain.trim())
        return null
    }

    private fun parseSearchBest(json: String, targetTitle: String, durationMs: Long): CachedLyrics? {
        val normTarget = targetTitle.lowercase()
        val objChunks = splitTopLevelObjects(json)
        var bestPlain: CachedLyrics? = null
        for (obj in objChunks) {
            val trackName = extractJsonString(obj, "trackName")?.lowercase().orEmpty()
            if (normTarget.isNotEmpty() && !trackName.contains(normTarget) && !normTarget.contains(trackName)) {
                continue
            }
            val durSecs = extractJsonNumber(obj, "duration")
            if (durationMs > 0L && durSecs != null && durSecs > 0.0) {
                val candMs = (durSecs * 1000.0).toLong()
                if (abs(candMs - durationMs) > MAX_DURATION_DIFF_MS) continue
            }
            val parsed = parseSingleResult(obj) ?: continue
            if (parsed is CachedLyrics.Synced) return parsed
            if (bestPlain == null) bestPlain = parsed
        }
        return bestPlain
    }

    private fun splitTopLevelObjects(json: String): List<String> {
        val list = ArrayList<String>()
        var depth = 0
        var start = -1
        var inStr = false
        var escape = false
        for (i in json.indices) {
            val ch = json[i]
            if (inStr) {
                if (escape) {
                    escape = false
                } else if (ch == '\\') {
                    escape = true
                } else if (ch == '"') {
                    inStr = false
                }
                continue
            }
            when (ch) {
                '"' -> inStr = true
                '{' -> {
                    if (depth == 0) start = i
                    depth += 1
                }
                '}' -> {
                    depth -= 1
                    if (depth == 0 && start >= 0) {
                        list.add(json.substring(start, i + 1))
                        start = -1
                    }
                }
            }
        }
        return list
    }

    private fun extractJsonNumber(json: String, key: String): Double? {
        val m = Regex(""""$key"\s*:\s*([0-9]+(?:\.[0-9]+)?)""").find(json) ?: return null
        return m.groupValues[1].toDoubleOrNull()
    }

    private fun extractJsonString(json: String, key: String): String? {
        val token = "\"$key\""
        val keyIdx = json.indexOf(token)
        if (keyIdx < 0) return null
        val colon = json.indexOf(':', keyIdx + token.length)
        if (colon < 0) return null
        var i = colon + 1
        while (i < json.length && json[i].isWhitespace()) i += 1
        if (i >= json.length || json[i] != '"') return null
        i += 1
        val sb = StringBuilder()
        while (i < json.length) {
            val ch = json[i++]
            when (ch) {
                '"' -> return sb.toString()
                '\\' -> {
                    if (i >= json.length) return null
                    when (val esc = json[i++]) {
                        '"' -> sb.append('"')
                        '\\' -> sb.append('\\')
                        '/' -> sb.append('/')
                        'n' -> sb.append('\n')
                        'r' -> sb.append('\r')
                        't' -> sb.append('\t')
                        'u' -> {
                            if (i + 4 > json.length) return null
                            sb.append(json.substring(i, i + 4).toInt(16).toChar())
                            i += 4
                        }
                        else -> sb.append(esc)
                    }
                }
                else -> sb.append(ch)
            }
        }
        return null
    }
}
