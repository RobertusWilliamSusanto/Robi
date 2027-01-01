package dev.robi.link.island

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import kotlin.math.abs

data class QuickNoteSlot(val id: Int, val body: String)

fun isTapWithinSlop(downX: Float, downY: Float, upX: Float, upY: Float, slop: Float): Boolean =
    abs(upX - downX) <= slop && abs(upY - downY) <= slop

class QuickNotesStore private constructor(private val file: File) {
    private var currentActiveId = 1
    private val slotBodies = Array(SLOT_COUNT) { "" }

    @Synchronized
    fun activeId(): Int = currentActiveId

    @Synchronized
    fun setActiveId(id: Int) {
        currentActiveId = id.coerceIn(1, SLOT_COUNT)
        saveAtomic()
    }

    @Synchronized
    fun getBody(id: Int): String = slotBodies[id.coerceIn(1, SLOT_COUNT) - 1]

    @Synchronized
    fun setBody(id: Int, raw: String) {
        val idx = id.coerceIn(1, SLOT_COUNT) - 1
        val normalized = raw.replace("\r\n", "\n").replace('\r', '\n')
        slotBodies[idx] = if (normalized.length > MAX_CHARS) normalized.substring(0, MAX_CHARS) else normalized
        saveAtomic()
    }

    @Synchronized
    fun slots(): List<QuickNoteSlot> =
        (1..SLOT_COUNT).map { QuickNoteSlot(it, slotBodies[it - 1]) }

    private fun saveAtomic() {
        val parent = file.parentFile
        if (parent != null && !parent.exists()) parent.mkdirs()
        val tmp = File(file.parentFile, "${file.name}.tmp")
        tmp.writeText(serialize(), Charsets.UTF_8)
        try {
            Files.move(
                tmp.toPath(),
                file.toPath(),
                StandardCopyOption.REPLACE_EXISTING,
                StandardCopyOption.ATOMIC_MOVE,
            )
        } catch (_: Exception) {
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
    }

    private fun serialize(): String = buildString {
        append("""{"schema_version":1,"active_id":""").append(currentActiveId).append(""","notes":[""")
        for (i in 0 until SLOT_COUNT) {
            if (i > 0) append(',')
            append("""{"id":""").append(i + 1).append(""","body":""").append(jsonStr(slotBodies[i])).append('}')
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
        MiniNotesReader(raw).applyInto(this)
    }

    private class MiniNotesReader(private val s: String) {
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
                                sb.append(s.substring(i, i + 4).toInt(16).toChar())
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

        private fun readInt(): Int {
            skipWs()
            val start = i
            if (i < s.length && s[i] == '-') i += 1
            while (i < s.length && s[i].isDigit()) i += 1
            return s.substring(start, i).toInt()
        }

        private fun skipValue() {
            skipWs()
            if (i >= s.length) return
            when (s[i]) {
                '"' -> readString()
                '{' -> {
                    i += 1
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
                    if (consume(']')) return
                    while (true) {
                        skipValue()
                        if (!consume(',')) {
                            consume(']')
                            break
                        }
                    }
                }
                else -> while (i < s.length && s[i] != ',' && s[i] != '}' && s[i] != ']') i += 1
            }
        }

        fun applyInto(store: QuickNotesStore) {
            try {
                if (!consume('{')) return
                while (i < s.length && !consume('}')) {
                    val key = readString()
                    if (!consume(':')) break
                    when (key) {
                        "active_id" -> store.currentActiveId = readInt().coerceIn(1, SLOT_COUNT)
                        "notes" -> {
                            if (consume('[') && !consume(']')) {
                                while (true) {
                                    if (consume('{')) {
                                        var id = 0
                                        var body = ""
                                        if (!consume('}')) {
                                            while (true) {
                                                val f = readString()
                                                consume(':')
                                                when (f) {
                                                    "id" -> id = readInt()
                                                    "body" -> body = readString()
                                                    else -> skipValue()
                                                }
                                                if (!consume(',')) {
                                                    consume('}')
                                                    break
                                                }
                                            }
                                        }
                                        if (id in 1..SLOT_COUNT) {
                                            val clean = body.replace("\r\n", "\n").replace('\r', '\n')
                                            store.slotBodies[id - 1] =
                                                if (clean.length > MAX_CHARS) clean.substring(0, MAX_CHARS) else clean
                                        }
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
                    consume(',')
                }
            } catch (_: Exception) {
                // Keep defaults on corrupted JSON.
            }
        }
    }

    companion object {
        const val SLOT_COUNT = 5
        const val MAX_CHARS = 8_000

        fun load(file: File): QuickNotesStore = QuickNotesStore(file).also { it.loadFromDisk() }

        private fun jsonStr(value: String): String = buildString(value.length + 2) {
            append('"')
            for (ch in value) {
                when (ch) {
                    '"' -> append("\\\"")
                    '\\' -> append("\\\\")
                    '\n' -> append("\\n")
                    '\r' -> append("\\r")
                    '\t' -> append("\\t")
                    else -> if (ch.code < 0x20) append("\\u%04x".format(ch.code)) else append(ch)
                }
            }
            append('"')
        }
    }
}
