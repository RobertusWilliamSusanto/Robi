package dev.robi.link

import dev.robi.link.island.QuickNotesStore
import dev.robi.link.island.isTapWithinSlop
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import kotlin.io.path.createTempDirectory

class QuickNotesStoreTest {
    @Test
    fun initializesFiveEmptySlotsAndNormalizesActiveId() {
        val dir = createTempDirectory("robi_qnotes_init").toFile()
        try {
            val store = QuickNotesStore.load(File(dir, "quick_notes.json"))
            assertEquals(QuickNotesStore.SLOT_COUNT, store.slots().size)
            assertEquals(1, store.activeId())
            assertEquals("", store.getBody(5))

            store.setActiveId(99)
            assertEquals(5, store.activeId())
            store.setActiveId(0)
            assertEquals(1, store.activeId())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun clampsBodyTo8000CharsAndNormalizesCrlfToLf() {
        val dir = createTempDirectory("robi_qnotes_clamp").toFile()
        try {
            val store = QuickNotesStore.load(File(dir, "quick_notes.json"))
            store.setBody(2, "line1\r\nline2\rline3")
            assertEquals("line1\nline2\nline3", store.getBody(2))

            val oversized = "x".repeat(8_500)
            store.setBody(3, oversized)
            assertEquals(QuickNotesStore.MAX_CHARS, store.getBody(3).length)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun persistsAtomicallyAcrossReloadAndHandlesEscapes() {
        val dir = createTempDirectory("robi_qnotes_persist").toFile()
        try {
            val file = File(dir, "quick_notes.json")
            val store = QuickNotesStore.load(file)
            val sample = "Quotes: \"hello\" \\ slash\nTab:\tok"
            store.setActiveId(4)
            store.setBody(4, sample)

            val reloaded = QuickNotesStore.load(file)
            assertEquals(4, reloaded.activeId())
            assertEquals(sample, reloaded.getBody(4))
            assertEquals("", reloaded.getBody(1))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun tapDetectorAcceptsWithinTouchSlopAndRejectsDragBeyondSlop() {
        assertTrue(isTapWithinSlop(100f, 40f, 106f, 45f, 16f))
        assertFalse(isTapWithinSlop(100f, 40f, 130f, 40f, 16f))
        assertFalse(isTapWithinSlop(100f, 40f, 100f, 70f, 16f))
    }
}
