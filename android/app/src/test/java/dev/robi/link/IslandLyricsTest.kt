package dev.robi.link

import dev.robi.link.island.CachedLyrics
import dev.robi.link.island.LrcLine
import dev.robi.link.island.LrcParser
import dev.robi.link.island.LyricsCache
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import kotlin.io.path.createTempDirectory

class IslandLyricsTest {
    @Test
    fun parsesMultiTimestampLrcCentisecondsAndMilliseconds() {
        val raw = """
            [ti:Sample]
            [ar:Artist]
            [00:10.50]First line
            [00:05.125][00:20.00] Chorus line
            [00:15.20]
            bad line without timestamp
        """.trimIndent()
        val parsed = LrcParser.parseLrc(raw)
        assertEquals(
            listOf(
                LrcLine(5_125L, "Chorus line"),
                LrcLine(10_500L, "First line"),
                LrcLine(20_000L, "Chorus line"),
            ),
            parsed,
        )
    }

    @Test
    fun activeLineAtSelectsLatestTimestampNotExceedingPosition() {
        val lines = listOf(
            LrcLine(2_000L, "Intro"),
            LrcLine(8_500L, "Verse 1"),
            LrcLine(15_000L, "Chorus"),
        )
        assertNull(LrcParser.activeLineAt(lines, 1_999L))
        assertEquals("Intro", LrcParser.activeLineAt(lines, 2_000L))
        assertEquals("Verse 1", LrcParser.activeLineAt(lines, 14_999L))
        assertEquals("Chorus", LrcParser.activeLineAt(lines, 25_000L))
    }

    @Test
    fun sanitizesYoutubeTopicArtistAndVideoTitleTags() {
        assertEquals("Coldplay", LrcParser.sanitizeArtist("Coldplay - Topic"))
        assertEquals("Radiohead", LrcParser.sanitizeArtist("  Radiohead - topic  "))
        assertEquals("Yellow", LrcParser.sanitizeTitle("Yellow (Official Music Video)"))
        assertEquals("Fix You", LrcParser.sanitizeTitle("Fix You [Lyrics] -"))
        assertEquals("Creep", LrcParser.sanitizeTitle("Creep (Official Audio) |"))
    }

    @Test
    fun stripsVersionTagsAndExtractsPrimaryArtist() {
        assertEquals("Nights", LrcParser.stripVersionTags("Nights (Acoustic Version) [Live]"))
        assertEquals("Clocks", LrcParser.stripVersionTags("Clocks (2002 Remaster)"))
        assertEquals("Drake", LrcParser.extractPrimaryArtist("Drake feat. Rihanna"))
        assertEquals("Daft Punk", LrcParser.extractPrimaryArtist("Daft Punk, Pharrell Williams"))
        assertEquals("coldplay\u001fyellow", LrcParser.normalizedTrackKey("Coldplay", "Yellow"))
    }

    @Test
    fun cachePersistsRoundTripAndEvictsOldestBeyond50Tracks() {
        val dir = createTempDirectory("robi_island_cache_test").toFile()
        try {
            val file = File(dir, "lyrics_cache.json")
            val cache = LyricsCache.load(file)
            for (i in 1..52) {
                val entry = if (i % 2 == 0) {
                    CachedLyrics.Synced(listOf(LrcLine(i * 1000L, "Line $i \"quoted\"\nnext")))
                } else {
                    CachedLyrics.Plain("Plain $i")
                }
                cache.put("artist$i\u001ftitle$i", entry)
            }
            assertEquals(LyricsCache.MAX_ENTRIES, cache.size())
            assertNull(cache.get("artist1\u001ftitle1"))
            assertNull(cache.get("artist2\u001ftitle2"))

            cache.markSessionMiss("miss\u001ftrack")
            assertTrue(cache.isSessionMiss("miss\u001ftrack"))

            val reloaded = LyricsCache.load(file)
            assertEquals(LyricsCache.MAX_ENTRIES, reloaded.size())
            assertFalse(reloaded.isSessionMiss("miss\u001ftrack"))
            assertEquals(
                CachedLyrics.Synced(listOf(LrcLine(52_000L, "Line 52 \"quoted\"\nnext"))),
                reloaded.get("artist52\u001ftitle52"),
            )
            assertEquals(CachedLyrics.Plain("Plain 51"), reloaded.get("artist51\u001ftitle51"))
        } finally {
            dir.deleteRecursively()
        }
    }
}
