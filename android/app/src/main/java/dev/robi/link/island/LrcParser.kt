package dev.robi.link.island

data class LrcLine(val timeMs: Long, val text: String)

object LrcParser {
    private val VIDEO_TAGS = listOf(
        "(official music video)",
        "[official music video]",
        "(official lyric video)",
        "[official lyric video]",
        "(official video)",
        "[official video]",
        "(official audio)",
        "[official audio]",
        "(lyric video)",
        "[lyric video]",
        "(lyrics)",
        "[lyrics]",
        "(audio)",
        "[audio]",
    )

    private val COLLAB_SEPS = listOf(
        ",",
        "&",
        " feat. ",
        " ft. ",
        " featuring ",
        " with ",
        " x ",
    )

    private val TIMESTAMP_REGEX = Regex("""\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?]""")

    private fun collapseSpaces(s: String): String = buildString(s.length) {
        var prevSpace = true
        for (ch in s) {
            if (ch.isWhitespace()) {
                if (!prevSpace) {
                    append(' ')
                    prevSpace = true
                }
            } else {
                append(ch)
                prevSpace = false
            }
        }
        if (isNotEmpty() && last() == ' ') {
            deleteCharAt(lastIndex)
        }
    }

    fun sanitizeArtist(raw: String): String {
        var s = raw.trim()
        while (s.lowercase().endsWith(" - topic")) {
            s = s.substring(0, s.length - " - topic".length).trimEnd()
        }
        return collapseSpaces(s)
    }

    fun sanitizeTitle(raw: String): String {
        var s = raw.trim()
        while (true) {
            val lower = s.lowercase()
            var removed = false
            for (tag in VIDEO_TAGS) {
                val idx = lower.indexOf(tag)
                if (idx >= 0) {
                    s = s.substring(0, idx) + " " + s.substring(idx + tag.length)
                    removed = true
                    break
                }
            }
            if (!removed) break
        }
        return collapseSpaces(s).trimEnd { it == '-' || it == '|' || it.isWhitespace() }
    }

    fun extractPrimaryArtist(artist: String): String {
        val trimmed = artist.trim()
        if (trimmed.isEmpty()) return ""
        val lower = trimmed.lowercase()
        val earliest = COLLAB_SEPS.mapNotNull { sep -> lower.indexOf(sep).takeIf { it >= 0 } }.minOrNull()
        if (earliest != null) {
            val primary = trimmed.substring(0, earliest).trim()
            if (primary.isNotEmpty()) return primary
        }
        return trimmed
    }

    fun stripVersionTags(title: String): String {
        val original = collapseSpaces(title)
        if (original.isEmpty() || (!original.contains('(') && !original.contains('['))) {
            return original
        }
        val out = StringBuilder(original.length)
        var parenDepth = 0
        var bracketDepth = 0
        for (ch in original) {
            when (ch) {
                '(' -> {
                    if (parenDepth == 0 && bracketDepth == 0) out.append(' ')
                    parenDepth += 1
                }
                '[' -> {
                    if (parenDepth == 0 && bracketDepth == 0) out.append(' ')
                    bracketDepth += 1
                }
                ')' -> {
                    if (parenDepth > 0) parenDepth -= 1 else if (bracketDepth == 0) out.append(ch)
                }
                ']' -> {
                    if (bracketDepth > 0) bracketDepth -= 1 else if (parenDepth == 0) out.append(ch)
                }
                else -> if (parenDepth == 0 && bracketDepth == 0) out.append(ch)
            }
        }
        val cleaned = collapseSpaces(out.toString()).trim { it == '-' || it == '|' || it.isWhitespace() }
        return cleaned.ifEmpty { original }
    }

    fun normalizedTrackKey(artist: String, title: String): String =
        "${artist.lowercase()}\u001f${title.lowercase()}"

    fun parseLrc(raw: String): List<LrcLine> {
        val result = ArrayList<LrcLine>()
        for (line in raw.lineSequence()) {
            val trimmed = line.trim()
            if (!trimmed.startsWith('[')) continue
            val times = ArrayList<Long>(2)
            var cursor = 0
            while (cursor < trimmed.length) {
                val m = TIMESTAMP_REGEX.matchAt(trimmed, cursor) ?: break
                val min = m.groupValues[1].toLongOrNull() ?: break
                val sec = m.groupValues[2].toLongOrNull() ?: break
                val fracRaw = m.groupValues[3]
                val fracMs = when (fracRaw.length) {
                    0 -> 0L
                    1 -> (fracRaw.toLongOrNull() ?: 0L) * 100L
                    2 -> (fracRaw.toLongOrNull() ?: 0L) * 10L
                    else -> fracRaw.substring(0, 3).toLongOrNull() ?: 0L
                }
                times.add(min * 60_000L + sec * 1_000L + fracMs)
                cursor = m.range.last + 1
            }
            if (times.isEmpty()) continue
            val lyric = trimmed.substring(cursor).trim()
            if (lyric.isEmpty()) continue
            for (t in times) {
                result.add(LrcLine(t, lyric))
            }
        }
        result.sortBy { it.timeMs }
        return result
    }

    fun activeLineAt(lines: List<LrcLine>, positionMs: Long): String? {
        var active: String? = null
        for (line in lines) {
            if (line.timeMs <= positionMs) {
                active = line.text
            } else {
                break
            }
        }
        return active
    }
}
