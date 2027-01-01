package dev.robi.link.island

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption

sealed class CachedLyrics {
    data class Synced(val lines: List<LrcLine>) : CachedLyrics()
    data class Plain(val text: String) : CachedLyrics()
}

class LyricsCache private constructor(private val file: File) {
    private val entries = LinkedHashMap<String, CachedLyrics>()
    private val sessionMisses = HashSet<String>()

    @Synchronized
    fun get(key: String): CachedLyrics? = entries[key]

    @Synchronized
    fun put(key: String, value: CachedLyrics) {
        sessionMisses.remove(key)
        entries.remove(key)
        entries[key] = value
        while (entries.size > MAX_ENTRIES) {
            val firstKey = entries.entries.iterator().next().key
            entries.remove(firstKey)
        }
        saveAtomic()
    }

    @Synchronized
    fun isSessionMiss(key: String): Boolean = key in sessionMisses

    @Synchronized
    fun markSessionMiss(key: String) {
        sessionMisses.add(key)
    }

    @Synchronized
    fun size(): Int = entries.size

    private fun saveAtomic() {
        val parent = file.parentFile
        if (parent != null && !parent.exists()) parent.mkdirs()
        val tmp = File(file.parentFile, "${file.name}.tmp")
        tmp.writeText(serialize(), Charsets.UTF_8)
        try {
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
        } catch (_: Exception) {
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
    }

    private fun serialize(): String = buildString {
        append("""{"schema_version":1,"entries":[""")
        var firstEntry = true
        for ((k, v) in entries) {
            if (!firstEntry) append(',')
            firstEntry = false
            append("""{"key":""").append(jsonStr(k))
            when (v) {
                is CachedLyrics.Synced -> {
                    append(""","type":"synced","lines":[""")
                    v.lines.forEachIndexed { idx, line ->
                        if (idx > 0) append(',')
                        append('[').append(line.timeMs).append(',').append(jsonStr(line.text)).append(']')
                    }
                    append("]}")
                }
                is CachedLyrics.Plain -> {
                    append(""","type":"plain","text":""").append(jsonStr(v.text)).append("}")
                }
            }
        }
        append("]}")
    }

    private fun loadFromDisk() {
        if (!file.exists()) return
        val raw = try {
            file.readText(Charsets.UTF_8)
        } catch (_: Exception) {
            return
        }
        val parsed = MiniJsonReader(raw).parseEntries()
        for ((k, v) in parsed) {
            entries[k] = v
            while (entries.size > MAX_ENTRIES) {
                val firstKey = entries.entries.iterator().next().key
                entries.remove(firstKey)
            }
        }
    }

    private class MiniJsonReader(private val s: String) {
        private var i = 0

        private fun skipWs() {
            while (i < s.length && s[i].isWhitespace()) i += 1
        }

        private fun consume(ch: Char): Boolean {
            skipWs()
            if (i < s.length && s[i] == ch) {
                i += 1
                return true
            }
            return false
        }

        private fun readString(): String {
            skipWs()
            if (i >= s.length || s[i] != '"') error("Expected string")
            i += 1
            val sb = StringBuilder()
            while (i < s.length) {
                val ch = s[i++]
                when (ch) {
                    '"' -> return sb.toString()
                    '\\' -> {
                        if (i >= s.length) error("Bad escape")
                        when (val esc = s[i++]) {
                            '"' -> sb.append('"')
                            '\\' -> sb.append('\\')
                            '/' -> sb.append('/')
                            'n' -> sb.append('\n')
                            'r' -> sb.append('\r')
                            't' -> sb.append('\t')
                            'b' -> sb.append('\b')
                            'f' -> sb.append('\u000C')
                            'u' -> {
                                if (i + 4 > s.length) error("Bad unicode escape")
                                val code = s.substring(i, i + 4).toInt(16)
                                sb.append(code.toChar())
                                i += 4
                            }
                            else -> sb.append(esc)
                        }
                    }
                    else -> sb.append(ch)
                }
            }
            error("Unterminated string")
        }

        private fun readLong(): Long {
            skipWs()
            val start = i
            if (i < s.length && s[i] == '-') i += 1
            while (i < s.length && s[i].isDigit()) i += 1
            return s.substring(start, i).toLong()
        }

        private fun skipValue() {
            skipWs()
            if (i >= s.length) return
            when (s[i]) {
                '"' -> readString()
                '{' -> {
                    i += 1
                    skipWs()
                    if (consume('}')) return
                    while (true) {
                        readString()
                        consume(':')
                        skipValue()
                        if (!consume(',')) {
                            consume('}')
                            break
                        }
                    }
                }
                '[' -> {
                    i += 1
                    skipWs()
                    if (consume(']')) return
                    while (true) {
                        skipValue()
                        if (!consume(',')) {
                            consume(']')
                            break
                        }
                    }
                }
                else -> {
                    while (i < s.length && s[i] != ',' && s[i] != '}' && s[i] != ']') i += 1
                }
            }
        }

        fun parseEntries(): List<Pair<String, CachedLyrics>> {
            return try {
                val out = ArrayList<Pair<String, CachedLyrics>>()
                if (!consume('{')) return emptyList()
                while (i < s.length && !consume('}')) {
                    val field = readString()
                    if (!consume(':')) break
                    if (field == "entries" && consume('[')) {
                        if (!consume(']')) {
                            while (true) {
                                parseEntryObject()?.let { out.add(it) }
                                if (!consume(',')) {
                                    consume(']')
                                    break
                                }
                            }
                        }
                    } else {
                        skipValue()
                    }
                    consume(',')
                }
                out
            } catch (_: Exception) {
                emptyList()
            }
        }

        private fun parseEntryObject(): Pair<String, CachedLyrics>? {
            if (!consume('{')) return null
            var key = ""
            var type = ""
            var text = ""
            val lines = ArrayList<LrcLine>()
            if (!consume('}')) {
                while (true) {
                    val f = readString()
                    consume(':')
                    when (f) {
                        "key" -> key = readString()
                        "type" -> type = readString()
                        "text" -> text = readString()
                        "lines" -> {
                            if (consume('[') && !consume(']')) {
                                while (true) {
                                    if (consume('[')) {
                                        val t = readLong()
                                        consume(',')
                                        val txt = readString()
                                        consume(']')
                                        lines.add(LrcLine(t, txt))
                                    } else {
                                        skipValue()
                                    }
                                    if (!consume(',')) {
                                        consume(']')
                                        break
                                    }
                                }
                            }
                        }
                        else -> skipValue()
                    }
                    if (!consume(',')) {
                        consume('}')
                        break
                    }
                }
            }
            if (key.isEmpty()) return null
            return when (type) {
                "synced" -> if (lines.isNotEmpty()) key to CachedLyrics.Synced(lines) else null
                "plain" -> if (text.isNotEmpty()) key to CachedLyrics.Plain(text) else null
                else -> null
            }
        }
    }

    companion object {
        const val MAX_ENTRIES = 50

        fun load(file: File): LyricsCache = LyricsCache(file).also { it.loadFromDisk() }

        private fun jsonStr(value: String): String = buildString(value.length + 2) {
            append('"')
            for (ch in value) {
                when (ch) {
                    '"' -> append("\\\"")
                    '\\' -> append("\\\\")
                    '\n' -> append("\\n")
                    '\r' -> append("\\r")
                    '\t' -> append("\\t")
                    else -> {
                        if (ch.code < 0x20) {
                            append("\\u%04x".format(ch.code))
                        } else {
                            append(ch)
                        }
                    }
                }
            }
            append('"')
        }
    }
}
