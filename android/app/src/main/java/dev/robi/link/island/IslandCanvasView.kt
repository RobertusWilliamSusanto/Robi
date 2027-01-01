package dev.robi.link.island

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import android.text.TextUtils
import android.util.TypedValue
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.animation.DecelerateInterpolator

enum class IslandMode { COLLAPSED, LYRICS_PILL, EXPANDED }

enum class EyeMood { OPEN, FOCUS, HAPPY, SLEEPY }

enum class IslandAction {
    TOGGLE_EXPAND,
    COLLAPSE,
    MEDIA_PREV,
    MEDIA_PLAY_PAUSE,
    MEDIA_NEXT,
    LINK_PUSH_CLIP,
    LINK_PULL_CLIP,
    OPEN_NOTES,
    SEND_FILE,
    POMO_TOGGLE,
    POMO_RESET,
}

data class IslandRenderState(
    val mode: IslandMode = IslandMode.COLLAPSED,
    val eyeMood: EyeMood = EyeMood.OPEN,
    val trackTitle: String = "",
    val trackArtist: String = "",
    val isPlaying: Boolean = false,
    val lyricLine: String = "",
    val chargingPeekText: String = "",
    val pomoText: String = "25:00",
    val pomoRunning: Boolean = false,
    val scalePct: Int = 100,
    val cutoutClearancePx: Int = 0,
)

class IslandCanvasView(
    context: Context,
    private val onAction: (IslandAction) -> Unit,
) : View(context) {
    private val density = resources.displayMetrics.density
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop.toFloat()
    private fun dp(v: Float): Float = v * density * (state.scalePct / 100f)

    private var state = IslandRenderState()
    private var blinkProgress = 0f
    private var blinkAnim: ValueAnimator? = null
    private var morphAnim: ValueAnimator? = null
    private var curW = 108f * density
    private var curH = 30f * density
    private var curR = 15f * density

    private var downX = 0f
    private var downY = 0f
    private var downActive = false
    private var pressedAction: IslandAction? = null

    private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = Color.parseColor("#24FFFFFF")
        strokeWidth = 1f * density
    }
    private val wellPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = Color.parseColor("#14FFFFFF")
    }
    private val pressedPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = Color.parseColor("#33FFFFFF")
    }
    private val accentPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = Color.parseColor("#384F9CF9")
    }
    private val eyeFillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val eyeStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val textPrimary = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#F4F4F6")
        textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 12f, resources.displayMetrics)
        isFakeBoldText = true
    }
    private val lyricsPaint = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#F4F4F6")
        textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 12.5f, resources.displayMetrics)
        isFakeBoldText = true
    }
    private val chargingPaint = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#22C55E")
        textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 12.5f, resources.displayMetrics)
        isFakeBoldText = true
    }
    private val textSecondary = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#A8A8B3")
        textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 10.5f, resources.displayMetrics)
    }
    private val textTimer = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#F4F4F6")
        textSize = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 15f, resources.displayMetrics)
        isFakeBoldText = true
        fontFeatureSettings = "tnum"
    }

    private val cardRect = RectF()
    private val eyeRect = RectF()
    private val happyPath = Path()
    private var cachedLyricText = ""
    private var cachedLyricWidth = -1
    private var cachedLyricCharging = false
    private var cachedLyricLayout: StaticLayout? = null

    // Hit zones inside Expanded card (recomputed on draw).
    private val prevRect = RectF()
    private val playRect = RectF()
    private val nextRect = RectF()
    private val pushRect = RectF()
    private val pullRect = RectF()
    private val notesRect = RectF()
    private val fileRect = RectF()
    private val pomoToggleRect = RectF()
    private val pomoResetRect = RectF()
    private val closeRect = RectF()

    private fun clearancePx(cutoutClearancePx: Int): Int =
        if (cutoutClearancePx > 0) cutoutClearancePx else (28f * density).toInt()

    private fun visualPillSizePx(
        target: IslandMode,
        scalePct: Int,
        screenWidthPx: Int,
        cutoutClearancePx: Int,
    ): Pair<Int, Int> {
        val s = density * (scalePct / 100f)
        val clearance = clearancePx(cutoutClearancePx)
        return when (target) {
            IslandMode.COLLAPSED -> (112f * s).toInt() to (30f * s).toInt()
            IslandMode.LYRICS_PILL -> {
                val width = minOf((308f * s).toInt(), (screenWidthPx * 0.88f).toInt())
                val height = maxOf((62f * s).toInt(), clearance + (40f * s).toInt())
                width to height
            }
            IslandMode.EXPANDED -> {
                val width = minOf((328f * s).toInt(), (screenWidthPx * 0.90f).toInt())
                width to (clearance + (160f * s).toInt())
            }
        }
    }

    /** Returns overlay window bounds; COLLAPSED enforces a >= 44 dp touch hit area vertically. */
    fun currentTargetSizePx(
        target: IslandMode,
        scalePct: Int,
        screenWidthPx: Int = resources.displayMetrics.widthPixels,
        cutoutClearancePx: Int = state.cutoutClearancePx,
    ): Pair<Int, Int> {
        val (vw, vh) = visualPillSizePx(target, scalePct, screenWidthPx, cutoutClearancePx)
        val winH = if (target == IslandMode.COLLAPSED) {
            maxOf(vh, (44f * density).toInt())
        } else {
            vh
        }
        return vw to winH
    }

    fun updateState(next: IslandRenderState, animateMorph: Boolean) {
        val prevMode = state.mode
        val prevScale = state.scalePct
        val prevClearance = state.cutoutClearancePx
        state = next
        val (tw, th) = visualPillSizePx(
            next.mode,
            next.scalePct,
            resources.displayMetrics.widthPixels,
            next.cutoutClearancePx,
        )
        val tr = when (next.mode) {
            IslandMode.COLLAPSED -> th / 2f
            IslandMode.LYRICS_PILL -> dp(22f)
            IslandMode.EXPANDED -> dp(20f)
        }

        if (animateMorph && (prevMode != next.mode || prevScale != next.scalePct || prevClearance != next.cutoutClearancePx)) {
            morphAnim?.cancel()
            val sw = curW
            val sh = curH
            val sr = curR
            morphAnim = ValueAnimator.ofFloat(0f, 1f).apply {
                duration = 185L
                interpolator = DecelerateInterpolator()
                addUpdateListener { anim ->
                    val f = anim.animatedValue as Float
                    curW = sw + (tw - sw) * f
                    curH = sh + (th - sh) * f
                    curR = sr + (tr - sr) * f
                    invalidate()
                }
                start()
            }
        } else {
            morphAnim?.cancel()
            curW = tw.toFloat()
            curH = th.toFloat()
            curR = tr
            invalidate()
        }
    }

    fun triggerBlink() {
        if (state.eyeMood == EyeMood.HAPPY || state.eyeMood == EyeMood.SLEEPY) return
        blinkAnim?.cancel()
        blinkAnim = ValueAnimator.ofFloat(0f, 1f, 1f, 0f).apply {
            duration = 200L
            addUpdateListener { anim ->
                blinkProgress = anim.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    fun cancelAnimations() {
        morphAnim?.cancel()
        morphAnim = null
        blinkAnim?.cancel()
        blinkAnim = null
        blinkProgress = 0f
    }

    override fun onDetachedFromWindow() {
        cancelAnimations()
        super.onDetachedFromWindow()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat().coerceAtLeast(1f)
        val drawW = curW.coerceAtMost(w)
        val drawH = curH.coerceAtMost(height.toFloat().coerceAtLeast(1f))
        val left = (w - drawW) * 0.5f
        cardRect.set(left + 1f, 1f, left + drawW - 1f, drawH - 1f)

        bgPaint.color = if (state.mode == IslandMode.EXPANDED) {
            Color.parseColor("#F2101014")
        } else {
            Color.parseColor("#EB101014")
        }
        canvas.drawRoundRect(cardRect, curR, curR, bgPaint)
        canvas.drawRoundRect(cardRect, curR, curR, borderPaint)

        when (state.mode) {
            IslandMode.COLLAPSED -> {
                drawEyes(canvas, cardRect.left + dp(16f), cardRect.centerY())
            }
            IslandMode.LYRICS_PILL -> {
                val clearance = clearancePx(state.cutoutClearancePx).toFloat()
                val bandTop = cardRect.top + clearance + dp(4f)
                val bandBottom = (cardRect.bottom - dp(6f)).coerceAtLeast(bandTop + dp(16f))
                val bandCenterY = (bandTop + bandBottom) * 0.5f

                // Mini Robi Eyes + 2-line centered text strictly below camera cutout.
                val isCharging = state.chargingPeekText.isNotEmpty()
                drawEyes(
                    canvas,
                    cardRect.left + dp(12f),
                    bandCenterY,
                    eyeScale = 0.82f,
                    overrideMood = if (isCharging) EyeMood.HAPPY else null,
                )
                val sidePad = dp(30f)
                val textLeft = cardRect.left + sidePad
                val availW = (cardRect.right - sidePad - textLeft).toInt().coerceAtLeast(16)
                val label = if (isCharging) {
                    state.chargingPeekText
                } else {
                    state.lyricLine.ifBlank { state.trackTitle }
                }
                val layout = getOrBuildLyricLayout(label, availW, isCharging)
                val drawY = bandTop + ((bandBottom - bandTop) - layout.height) * 0.5f
                canvas.save()
                canvas.translate(textLeft, drawY)
                layout.draw(canvas)
                canvas.restore()
            }
            IslandMode.EXPANDED -> {
                drawExpanded(canvas)
            }
        }
    }

    private fun getOrBuildLyricLayout(text: String, widthPx: Int, charging: Boolean): StaticLayout {
        val existing = cachedLyricLayout
        if (existing != null && cachedLyricText == text && cachedLyricWidth == widthPx && cachedLyricCharging == charging) {
            return existing
        }
        val paint = if (charging) chargingPaint else lyricsPaint
        val built = StaticLayout.Builder.obtain(text, 0, text.length, paint, widthPx)
            .setAlignment(Layout.Alignment.ALIGN_CENTER)
            .setMaxLines(2)
            .setEllipsize(TextUtils.TruncateAt.END)
            .setIncludePad(false)
            .build()
        cachedLyricText = text
        cachedLyricWidth = widthPx
        cachedLyricCharging = charging
        cachedLyricLayout = built
        return built
    }

    private fun drawEyes(
        canvas: Canvas,
        leftX: Float,
        centerY: Float,
        eyeScale: Float = 1f,
        overrideMood: EyeMood? = null,
    ) {
        val mood = overrideMood ?: state.eyeMood
        val eyeW = dp(5f) * eyeScale
        val baseH = dp(8f) * eyeScale
        val gap = dp(5f) * eyeScale
        when (mood) {
            EyeMood.HAPPY -> {
                eyeStrokePaint.color = Color.parseColor("#22C55E")
                eyeStrokePaint.strokeWidth = dp(1.8f) * eyeScale
                for (i in 0..1) {
                    val cx = leftX + i * (eyeW + gap) + eyeW * 0.5f
                    happyPath.reset()
                    happyPath.moveTo(cx - eyeW * 0.5f, centerY + dp(1.5f) * eyeScale)
                    happyPath.quadTo(cx, centerY - dp(3.5f) * eyeScale, cx + eyeW * 0.5f, centerY + dp(1.5f) * eyeScale)
                    canvas.drawPath(happyPath, eyeStrokePaint)
                }
            }
            EyeMood.SLEEPY -> {
                eyeStrokePaint.color = Color.parseColor("#6E6E78")
                eyeStrokePaint.strokeWidth = dp(1.5f) * eyeScale
                canvas.drawLine(leftX, centerY - dp(0.6f), leftX + eyeW, centerY + dp(0.6f), eyeStrokePaint)
                val rx = leftX + eyeW + gap
                canvas.drawLine(rx, centerY + dp(0.6f), rx + eyeW, centerY - dp(0.6f), eyeStrokePaint)
            }
            EyeMood.OPEN, EyeMood.FOCUS -> {
                eyeFillPaint.color = if (mood == EyeMood.FOCUS) {
                    Color.parseColor("#F97316")
                } else {
                    Color.parseColor("#F4F4F6")
                }
                val h = (baseH * (1f - blinkProgress)).coerceAtLeast(dp(1.5f))
                val top = centerY - h * 0.5f
                val rad = dp(2.5f).coerceAtMost(h * 0.5f)
                for (i in 0..1) {
                    val x = leftX + i * (eyeW + gap)
                    eyeRect.set(x, top, x + eyeW, top + h)
                    canvas.drawRoundRect(eyeRect, rad, rad, eyeFillPaint)
                }
            }
        }
    }

    private fun drawButton(
        canvas: Canvas,
        rect: RectF,
        label: String,
        action: IslandAction,
        accent: Boolean = false,
    ) {
        val paint = when {
            pressedAction == action -> pressedPaint
            accent -> accentPaint
            else -> wellPaint
        }
        canvas.drawRoundRect(rect, dp(9f), dp(9f), paint)
        val w = textPrimary.measureText(label)
        val bx = rect.centerX() - w * 0.5f
        val by = rect.centerY() - (textPrimary.descent() + textPrimary.ascent()) * 0.5f
        canvas.drawText(label, bx, by, textPrimary)
    }

    private fun drawExpanded(canvas: Canvas) {
        val pad = dp(14f)
        val left = cardRect.left + pad
        val right = cardRect.right - pad
        val top = cardRect.top + clearancePx(state.cutoutClearancePx).toFloat() + dp(4f)

        // Header: Robi Eyes + track title/artist + collapse button strictly below cutout.
        drawEyes(canvas, left, top + dp(12f))
        closeRect.set(right - dp(28f), top, right, top + dp(26f))
        drawButton(canvas, closeRect, "×", IslandAction.COLLAPSE)

        val titleAvail = (closeRect.left - (left + dp(24f)) - dp(8f)).coerceAtLeast(20f)
        val titleText = state.trackTitle.ifBlank { "Robi Dynamic Island" }
        val titleClipped = TextUtils.ellipsize(titleText, textPrimary, titleAvail, TextUtils.TruncateAt.END)
        canvas.drawText(titleClipped.toString(), left + dp(24f), top + dp(12f), textPrimary)
        val sub = when {
            state.chargingPeekText.isNotEmpty() -> state.chargingPeekText
            state.trackArtist.isNotBlank() -> state.trackArtist
            else -> "Idle"
        }
        val subClipped = TextUtils.ellipsize(sub, textSecondary, titleAvail, TextUtils.TruncateAt.END)
        canvas.drawText(subClipped.toString(), left + dp(24f), top + dp(25f), textSecondary)

        val gap = dp(6f)
        val row1Top = top + dp(36f)
        val row1H = dp(32f)
        val mediaW = ((right - left) - gap * 2f) / 3f
        prevRect.set(left, row1Top, left + mediaW, row1Top + row1H)
        playRect.set(prevRect.right + gap, row1Top, prevRect.right + gap + mediaW, row1Top + row1H)
        nextRect.set(playRect.right + gap, row1Top, right, row1Top + row1H)
        drawButton(canvas, prevRect, "Prev", IslandAction.MEDIA_PREV)
        drawButton(canvas, playRect, if (state.isPlaying) "Pause" else "Play", IslandAction.MEDIA_PLAY_PAUSE, accent = true)
        drawButton(canvas, nextRect, "Next", IslandAction.MEDIA_NEXT)

        val row2Top = row1Top + row1H + gap
        val row2H = dp(32f)
        val toolW = ((right - left) - gap * 3f) / 4f
        pushRect.set(left, row2Top, left + toolW, row2Top + row2H)
        pullRect.set(pushRect.right + gap, row2Top, pushRect.right + gap + toolW, row2Top + row2H)
        notesRect.set(pullRect.right + gap, row2Top, pullRect.right + gap + toolW, row2Top + row2H)
        fileRect.set(notesRect.right + gap, row2Top, right, row2Top + row2H)
        drawButton(canvas, pushRect, "Push", IslandAction.LINK_PUSH_CLIP)
        drawButton(canvas, pullRect, "Pull", IslandAction.LINK_PULL_CLIP)
        drawButton(canvas, notesRect, "Notes", IslandAction.OPEN_NOTES)
        drawButton(canvas, fileRect, "File", IslandAction.SEND_FILE)

        val row3Top = row2Top + row2H + gap
        val row3H = dp(32f)
        val timerBaseline = row3Top + row3H * 0.5f - (textTimer.descent() + textTimer.ascent()) * 0.5f
        canvas.drawText(state.pomoText, left + dp(4f), timerBaseline, textTimer)
        pomoResetRect.set(right - dp(62f), row3Top, right, row3Top + row3H)
        pomoToggleRect.set(pomoResetRect.left - gap - dp(72f), row3Top, pomoResetRect.left - gap, row3Top + row3H)
        drawButton(canvas, pomoToggleRect, if (state.pomoRunning) "Pause" else "Focus", IslandAction.POMO_TOGGLE, accent = state.pomoRunning)
        drawButton(canvas, pomoResetRect, "Reset", IslandAction.POMO_RESET)
    }

    private fun hitTestAction(x: Float, y: Float): IslandAction? {
        if (state.mode != IslandMode.EXPANDED) return IslandAction.TOGGLE_EXPAND
        return when {
            closeRect.contains(x, y) -> IslandAction.COLLAPSE
            prevRect.contains(x, y) -> IslandAction.MEDIA_PREV
            playRect.contains(x, y) -> IslandAction.MEDIA_PLAY_PAUSE
            nextRect.contains(x, y) -> IslandAction.MEDIA_NEXT
            pushRect.contains(x, y) -> IslandAction.LINK_PUSH_CLIP
            pullRect.contains(x, y) -> IslandAction.LINK_PULL_CLIP
            notesRect.contains(x, y) -> IslandAction.OPEN_NOTES
            fileRect.contains(x, y) -> IslandAction.SEND_FILE
            pomoToggleRect.contains(x, y) -> IslandAction.POMO_TOGGLE
            pomoResetRect.contains(x, y) -> IslandAction.POMO_RESET
            else -> null
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.action) {
            MotionEvent.ACTION_OUTSIDE -> {
                return if (state.mode == IslandMode.EXPANDED) {
                    onAction(IslandAction.COLLAPSE)
                    true
                } else {
                    false
                }
            }
            MotionEvent.ACTION_DOWN -> {
                downX = event.x
                downY = event.y
                downActive = true
                pressedAction = hitTestAction(event.x, event.y)
                invalidate()
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (downActive && !isTapWithinSlop(downX, downY, event.x, event.y, touchSlop)) {
                    downActive = false
                    pressedAction = null
                    invalidate()
                }
                return true
            }
            MotionEvent.ACTION_CANCEL -> {
                downActive = false
                pressedAction = null
                invalidate()
                return false
            }
            MotionEvent.ACTION_UP -> {
                val shouldFire = downActive && isTapWithinSlop(downX, downY, event.x, event.y, touchSlop)
                val target = pressedAction ?: hitTestAction(event.x, event.y)
                downActive = false
                pressedAction = null
                invalidate()
                if (shouldFire && target != null) {
                    performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    onAction(target)
                }
                return true
            }
        }
        return false
    }
}
