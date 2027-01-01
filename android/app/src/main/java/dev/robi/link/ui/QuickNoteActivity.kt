package dev.robi.link.ui

import android.app.Activity
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.Editable
import android.text.InputFilter
import android.text.TextWatcher
import android.util.TypedValue
import android.view.Gravity
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import dev.robi.link.crypto.KeystoreVault
import dev.robi.link.island.QuickNotesStore
import dev.robi.link.net.LinkClient
import java.io.File
import java.util.concurrent.Executors

/**
 * Translucent popup editor for 5-slot Quick Notes so EditText never sits inside WindowManager overlay.
 */
class QuickNoteActivity : Activity() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val executor = Executors.newSingleThreadExecutor()
    private lateinit var store: QuickNotesStore
    private lateinit var editor: EditText
    private lateinit var counterView: TextView
    private val slotButtons = ArrayList<Button>(QuickNotesStore.SLOT_COUNT)
    private var suppressChange = false

    private val autosaveRunnable = Runnable {
        if (::store.isInitialized && ::editor.isInitialized) {
            store.setBody(store.activeId(), editor.text.toString())
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        store = QuickNotesStore.load(File(filesDir, "quick_notes.json"))
        setContentView(buildUi())
        loadActiveSlot()
    }

    override fun onPause() {
        flushSave()
        super.onPause()
    }

    override fun onDestroy() {
        mainHandler.removeCallbacks(autosaveRunnable)
        executor.shutdownNow()
        super.onDestroy()
    }

    private fun dp(v: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        v.toFloat(),
        resources.displayMetrics,
    ).toInt()

    private fun roundedBg(color: Int, radiusDp: Int): GradientDrawable = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(radiusDp).toFloat()
    }

    private fun buildUi(): LinearLayout {
        val backdrop = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setBackgroundColor(Color.parseColor("#80000000"))
            setPadding(dp(18), dp(24), dp(18), dp(24))
            setOnClickListener {
                flushSave()
                finish()
            }
        }

        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedBg(Color.parseColor("#F5101014"), 18)
            setPadding(dp(16), dp(14), dp(16), dp(14))
            isClickable = true
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        }

        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        header.addView(TextView(this).apply {
            text = "Quick Notes"
            textSize = 17f
            setTextColor(Color.parseColor("#F4F4F6"))
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        })
        counterView = TextView(this).apply {
            textSize = 11f
            setTextColor(Color.parseColor("#A8A8B3"))
        }
        header.addView(counterView)
        card.addView(header)

        val tabs = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(10), 0, dp(10))
        }
        for (slotId in 1..QuickNotesStore.SLOT_COUNT) {
            val btn = Button(this).apply {
                text = slotId.toString()
                isAllCaps = false
                textSize = 13f
                setTextColor(Color.parseColor("#F4F4F6"))
                layoutParams = LinearLayout.LayoutParams(0, dp(36), 1f).apply {
                    if (slotId > 1) marginStart = dp(6)
                }
                setOnClickListener { switchSlot(slotId) }
            }
            slotButtons.add(btn)
            tabs.addView(btn)
        }
        card.addView(tabs)

        editor = EditText(this).apply {
            hint = "Write a quick note..."
            setHintTextColor(Color.parseColor("#6E6E78"))
            setTextColor(Color.parseColor("#F4F4F6"))
            textSize = 14f
            gravity = Gravity.TOP or Gravity.START
            minLines = 6
            maxLines = 10
            background = roundedBg(Color.parseColor("#14FFFFFF"), 12)
            setPadding(dp(12), dp(10), dp(12), dp(10))
            filters = arrayOf(InputFilter.LengthFilter(QuickNotesStore.MAX_CHARS))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
                override fun afterTextChanged(s: Editable?) {
                    updateCounter(s?.length ?: 0)
                    if (!suppressChange) {
                        mainHandler.removeCallbacks(autosaveRunnable)
                        mainHandler.postDelayed(autosaveRunnable, 400L)
                    }
                }
            })
        }
        card.addView(editor)

        val actions = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(12), 0, 0)
        }
        fun actionBtn(label: String, bgHex: String, weight: Float, onClick: () -> Unit): Button =
            Button(this).apply {
                text = label
                isAllCaps = false
                textSize = 13f
                setTextColor(Color.parseColor("#F4F4F6"))
                background = roundedBg(Color.parseColor(bgHex), 10)
                layoutParams = LinearLayout.LayoutParams(0, dp(40), weight).apply {
                    marginEnd = dp(6)
                }
                setOnClickListener { onClick() }
            }

        actions.addView(actionBtn("Push to PC", "#2563EB", 1.4f) { pushNoteToPc() })
        actions.addView(actionBtn("Clear", "#3B1D24", 0.9f) {
            editor.setText("")
            flushSave()
        })
        actions.addView(
            actionBtn("Close", "#232732", 0.9f) {
                flushSave()
                finish()
            }.apply {
                (layoutParams as LinearLayout.LayoutParams).marginEnd = 0
            },
        )
        card.addView(actions)
        backdrop.addView(card)
        return backdrop
    }

    private fun switchSlot(nextId: Int) {
        if (nextId == store.activeId()) return
        flushSave()
        store.setActiveId(nextId)
        loadActiveSlot()
    }

    private fun loadActiveSlot() {
        val active = store.activeId()
        slotButtons.forEachIndexed { idx, btn ->
            val selected = idx + 1 == active
            btn.background = roundedBg(
                Color.parseColor(if (selected) "#2563EB" else "#232732"),
                9,
            )
        }
        suppressChange = true
        val body = store.getBody(active)
        editor.setText(body)
        editor.setSelection(body.length)
        updateCounter(body.length)
        suppressChange = false
    }

    private fun updateCounter(len: Int) {
        counterView.text = "$len / ${QuickNotesStore.MAX_CHARS}"
    }

    private fun flushSave() {
        mainHandler.removeCallbacks(autosaveRunnable)
        store.setBody(store.activeId(), editor.text.toString())
    }

    private fun pushNoteToPc() {
        flushSave()
        val text = editor.text.toString()
        if (text.isEmpty()) {
            toast("Note is empty")
            return
        }
        val info = KeystoreVault.loadPairing(this) ?: run {
            toast("Pair Robi Link first")
            return
        }
        executor.execute {
            val res = LinkClient.pushClipboard(info, text)
            info.wipePsk()
            runOnUiThread {
                if (res.isSuccess) {
                    toast("Note sent to PC clipboard")
                } else {
                    toast("Send failed: ${res.exceptionOrNull()?.message}")
                }
            }
        }
    }

    private fun toast(msg: String) {
        Toast.makeText(applicationContext, msg, Toast.LENGTH_SHORT).show()
    }
}
