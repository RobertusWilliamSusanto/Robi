package dev.robi.link.island

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.text.TextPaint
import android.text.TextUtils
import android.util.TypedValue
import android.view.MotionEvent
import android.view.View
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
    val pomoText: String = "25:00",
    val pomoRunning: Boolean = false,
    val scalePct: Int = 100,
)

class IslandCanvasView(
    context: Context,
    private val onAction: (IslandAction) -> Unit,
) : View(context) {
    private val density = resources.displayMetrics.density
    private fun dp(v: Float): Float = v * density * (state.scalePct / 100f)

    private var state = IslandRenderState()
    private var blinkProgress = 0f
    private var blinkAnim: ValueAnimator? = null
    private var morphAnim: ValueAnimator? = null
    private var curW = 108f * density
    private var curH = 30f * density
    private var curR = 15f * density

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

    // Hit zones inside Expanded card (recomputed on draw).
    private val prevRect = RectF()
    private val playRect = RectF()
    private val nextRect = RectF()
    private val pushRect = RectF()
    private val pullRect = RectF()
    private val pomoToggleRect = RectF()
    private val pomoResetRect = RectF()
    private val closeRect = RectF()

    fun currentTargetSizePx(target: IslandMode, scalePct: Int): Pair<Int, Int> {
        val s = density * (scalePct / 100f)
        return when (target) {
            IslandMode.COLLAPSED -> (108f * s).toInt() to (30f * s).toInt()
            IslandMode.LYRICS_PILL -> (276f * s).toInt() to (32f * s).toInt()
            IslandMode.EXPANDED -> (328f * s).toInt() to (156f * s).toInt()
        }
    }

    fun updateState(next: IslandRenderState, animateMorph: Boolean) {
        val prevMode = state.mode
        val prevScale = state.scalePct
        state = next
        val (tw, th) = currentTargetSizePx(next.mode, next.scalePct)
        val tr = if (next.mode == IslandMode.EXPANDED) dp(20f) else th / 2f

        if (animateMorph && (prevMode != next.mode || prevScale != next.scalePct)) {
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
                drawEyes(canvas, cardRect.left + dp(14f), cardRect.centerY())
                val textLeft = cardRect.left + dp(38f)
                val avail = (cardRect.right - dp(12f) - textLeft).coerceAtLeast(10f)
                val label = state.lyricLine.ifBlank { state.trackTitle }
                val clipped = TextUtils.ellipsize(label, textPrimary, avail, TextUtils.TruncateAt.END)
                val baseline = cardRect.centerY() - (textPrimary.descent() + textPrimary.ascent()) * 0.5f
                canvas.drawText(clipped.toString(), textLeft, baseline, textPrimary)
            }
            IslandMode.EXPANDED -> {
                drawExpanded(canvas)
            }
        }
    }

    private fun drawEyes(canvas: Canvas, leftX: Float, centerY: Float) {
        val eyeW = dp(5f)
        val baseH = dp(8f)
        val gap = dp(5f)
        when (state.eyeMood) {
            EyeMood.HAPPY -> {
                eyeStrokePaint.color = Color.parseColor("#22C55E")
                eyeStrokePaint.strokeWidth = dp(1.8f)
                for (i in 0..1) {
                    val cx = leftX + i * (eyeW + gap) + eyeW * 0.5f
                    happyPath.reset()
                    happyPath.moveTo(cx - eyeW * 0.5f, centerY + dp(1.5f))
                    happyPath.quadTo(cx, centerY - dp(3.5f), cx + eyeW * 0.5f, centerY + dp(1.5f))
                    canvas.drawPath(happyPath, eyeStrokePaint)
                }
            }
            EyeMood.SLEEPY -> {
                eyeStrokePaint.color = Color.parseColor("#6E6E78")
                eyeStrokePaint.strokeWidth = dp(1.5f)
                canvas.drawLine(leftX, centerY - dp(0.6f), leftX + eyeW, centerY + dp(0.6f), eyeStrokePaint)
                val rx = leftX + eyeW + gap
                canvas.drawLine(rx, centerY + dp(0.6f), rx + eyeW, centerY - dp(0.6f), eyeStrokePaint)
            }
            EyeMood.OPEN, EyeMood.FOCUS -> {
                eyeFillPaint.color = if (state.eyeMood == EyeMood.FOCUS) {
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

    private fun drawButton(canvas: Canvas, rect: RectF, label: String, accent: Boolean = false) {
        canvas.drawRoundRect(rect, dp(9f), dp(9f), if (accent) accentPaint else wellPaint)
        val w = textPrimary.measureText(label)
        val bx = rect.centerX() - w * 0.5f
        val by = rect.centerY() - (textPrimary.descent() + textPrimary.ascent()) * 0.5f
        canvas.drawText(label, bx, by, textPrimary)
    }

    private fun drawExpanded(canvas: Canvas) {
        val pad = dp(14f)
        val left = cardRect.left + pad
        val right = cardRect.right - pad
        val top = cardRect.top + dp(12f)

        // Header: Robi Eyes + track title/artist + collapse button.
        drawEyes(canvas, left, top + dp(12f))
        closeRect.set(right - dp(28f), top, right, top + dp(26f))
        drawButton(canvas, closeRect, "×")

        val titleAvail = (closeRect.left - (left + dp(24f)) - dp(8f)).coerceAtLeast(20f)
        val titleText = state.trackTitle.ifBlank { "Robi Dynamic Island" }
        val titleClipped = TextUtils.ellipsize(titleText, textPrimary, titleAvail, TextUtils.TruncateAt.END)
        canvas.drawText(titleClipped.toString(), left + dp(24f), top + dp(12f), textPrimary)
        val sub = if (state.trackArtist.isNotBlank()) state.trackArtist else "Idle"
        val subClipped = TextUtils.ellipsize(sub, textSecondary, titleAvail, TextUtils.TruncateAt.END)
        canvas.drawText(subClipped.toString(), left + dp(24f), top + dp(25f), textSecondary)

        // Row 1: Media controls.
        val row1Top = top + dp(38f)
        val row1H = dp(32f)
        val gap = dp(8f)
        val mediaW = ((right - left) - gap * 2f) / 3f
        prevRect.set(left, row1Top, left + mediaW, row1Top + row1H)
        playRect.set(prevRect.right + gap, row1Top, prevRect.right + gap + mediaW, row1Top + row1H)
        nextRect.set(playRect.right + gap, row1Top, right, row1Top + row1H)
        drawButton(canvas, prevRect, "Prev")
        drawButton(canvas, playRect, if (state.isPlaying) "Pause" else "Play", accent = true)
        drawButton(canvas, nextRect, "Next")

        // Row 2: Robi Link clipboard quick actions.
        val row2Top = row1Top + row1H + gap
        val row2H = dp(30f)
        val clipW = ((right - left) - gap) / 2f
        pushRect.set(left, row2Top, left + clipW, row2Top + row2H)
        pullRect.set(pushRect.right + gap, row2Top, right, row2Top + row2H)
        drawButton(canvas, pushRect, "Push Clip")
        drawButton(canvas, pullRect, "Pull Clip")

        // Row 3: Mini Pomodoro.
        val row3Top = row2Top + row2H + gap
        val row3H = dp(30f)
        val timerBaseline = row3Top + row3H * 0.5f - (textTimer.descent() + textTimer.ascent()) * 0.5f
        canvas.drawText(state.pomoText, left + dp(4f), timerBaseline, textTimer)
        pomoResetRect.set(right - dp(62f), row3Top, right, row3Top + row3H)
        pomoToggleRect.set(pomoResetRect.left - gap - dp(72f), row3Top, pomoResetRect.left - gap, row3Top + row3H)
        drawButton(canvas, pomoToggleRect, if (state.pomoRunning) "Pause" else "Focus", accent = state.pomoRunning)
        drawButton(canvas, pomoResetRect, "Reset")
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.action == MotionEvent.ACTION_OUTSIDE) {
            return if (state.mode == IslandMode.EXPANDED) {
                onAction(IslandAction.COLLAPSE)
                true
            } else {
                false
            }
        }
        if (event.action != MotionEvent.ACTION_UP) return true
        val x = event.x
        val y = event.y
        if (state.mode != IslandMode.EXPANDED) {
            onAction(IslandAction.TOGGLE_EXPAND)
            return true
        }
        val act = when {
            closeRect.contains(x, y) -> IslandAction.COLLAPSE
            prevRect.contains(x, y) -> IslandAction.MEDIA_PREV
            playRect.contains(x, y) -> IslandAction.MEDIA_PLAY_PAUSE
            nextRect.contains(x, y) -> IslandAction.MEDIA_NEXT
            pushRect.contains(x, y) -> IslandAction.LINK_PUSH_CLIP
            pullRect.contains(x, y) -> IslandAction.LINK_PULL_CLIP
            pomoToggleRect.contains(x, y) -> IslandAction.POMO_TOGGLE
            pomoResetRect.contains(x, y) -> IslandAction.POMO_RESET
            else -> null
        }
        act?.let(onAction)
        return true
    }
}
