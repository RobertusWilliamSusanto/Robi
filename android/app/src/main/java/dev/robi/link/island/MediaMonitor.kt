package dev.robi.link.island

import android.content.Context
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Handler
import android.os.Looper
import android.os.SystemClock

data class MediaInfo(
    val artist: String,
    val title: String,
    val durationMs: Long,
    val isPlaying: Boolean,
    val anchorPositionMs: Long,
    val anchorElapsedMs: Long,
) {
    fun currentPositionMs(): Long {
        if (!isPlaying) return anchorPositionMs.coerceAtLeast(0L)
        val delta = (SystemClock.elapsedRealtime() - anchorElapsedMs).coerceAtLeast(0L)
        val pos = anchorPositionMs + delta
        return if (durationMs > 0L) pos.coerceAtMost(durationMs) else pos
    }
}

class MediaMonitor(
    private val context: Context,
    private val onUpdate: (MediaInfo?) -> Unit,
) {
    private val handler = Handler(Looper.getMainLooper())
    private val sessionManager = context.getSystemService(Context.MEDIA_SESSION_SERVICE) as MediaSessionManager
    private var activeController: MediaController? = null
    private var started = false

    private val controllerCallback = object : MediaController.Callback() {
        override fun onMetadataChanged(metadata: MediaMetadata?) {
            emitSnapshot()
        }

        override fun onPlaybackStateChanged(state: PlaybackState?) {
            emitSnapshot()
        }

        override fun onSessionDestroyed() {
            attachBestController(emptyList())
        }
    }

    private val sessionsListener = MediaSessionManager.OnActiveSessionsChangedListener { controllers ->
        attachBestController(controllers.orEmpty())
    }

    fun start() {
        if (started || !RobiNotificationListenerService.isPermissionGranted(context)) return
        started = true
        val cn = RobiNotificationListenerService.componentName(context)
        try {
            sessionManager.addOnActiveSessionsChangedListener(sessionsListener, cn, handler)
            attachBestController(sessionManager.getActiveSessions(cn))
        } catch (_: SecurityException) {
            started = false
        }
    }

    fun stop() {
        if (!started) return
        started = false
        try {
            sessionManager.removeOnActiveSessionsChangedListener(sessionsListener)
        } catch (_: Exception) {
        }
        detachController()
    }

    fun playPause() {
        val c = activeController ?: return
        val playing = c.playbackState?.state == PlaybackState.STATE_PLAYING
        if (playing) c.transportControls.pause() else c.transportControls.play()
    }

    fun skipNext() {
        activeController?.transportControls?.skipToNext()
    }

    fun skipPrev() {
        activeController?.transportControls?.skipToPrevious()
    }

    private fun attachBestController(controllers: List<MediaController>) {
        val best = controllers.firstOrNull { it.playbackState?.state == PlaybackState.STATE_PLAYING }
            ?: controllers.firstOrNull()
        if (best?.sessionToken == activeController?.sessionToken) {
            emitSnapshot()
            return
        }
        detachController()
        activeController = best?.also {
            it.registerCallback(controllerCallback, handler)
        }
        emitSnapshot()
    }

    private fun detachController() {
        activeController?.let {
            try {
                it.unregisterCallback(controllerCallback)
            } catch (_: Exception) {
            }
        }
        activeController = null
    }

    private fun emitSnapshot() {
        val c = activeController
        if (c == null) {
            onUpdate(null)
            return
        }
        val md = c.metadata
        val ps = c.playbackState
        val title = md?.getString(MediaMetadata.METADATA_KEY_TITLE).orEmpty()
        val artist = md?.getString(MediaMetadata.METADATA_KEY_ARTIST)
            ?: md?.getString(MediaMetadata.METADATA_KEY_ALBUM_ARTIST)
            ?: ""
        if (title.isBlank() && artist.isBlank()) {
            onUpdate(null)
            return
        }
        val duration = (md?.getLong(MediaMetadata.METADATA_KEY_DURATION) ?: 0L).coerceAtLeast(0L)
        val playing = ps?.state == PlaybackState.STATE_PLAYING
        val anchorPos = (ps?.position ?: 0L).coerceAtLeast(0L)
        val anchorElapsed = ps?.lastPositionUpdateTime?.takeIf { it > 0L } ?: SystemClock.elapsedRealtime()
        onUpdate(
            MediaInfo(
                artist = artist,
                title = title,
                durationMs = duration,
                isPlaying = playing,
                anchorPositionMs = anchorPos,
                anchorElapsedMs = anchorElapsed,
            ),
        )
    }
}
