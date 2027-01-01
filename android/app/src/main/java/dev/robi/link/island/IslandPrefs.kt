package dev.robi.link.island

import android.content.Context

data class IslandConfig(
    val enabled: Boolean,
    val offsetXdp: Int,
    val offsetYdp: Int,
    val scalePct: Int,
)

object IslandPrefs {
    private const val PREFS_NAME = "robi_island_prefs"
    private const val KEY_ENABLED = "enabled"
    private const val KEY_OFFSET_X = "offset_x_dp"
    private const val KEY_OFFSET_Y = "offset_y_dp"
    private const val KEY_SCALE_PCT = "scale_pct"

    fun load(context: Context): IslandConfig {
        val sp = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return IslandConfig(
            enabled = sp.getBoolean(KEY_ENABLED, false),
            offsetXdp = sp.getInt(KEY_OFFSET_X, 0).coerceIn(-80, 80),
            offsetYdp = sp.getInt(KEY_OFFSET_Y, 0).coerceIn(-20, 60),
            scalePct = sp.getInt(KEY_SCALE_PCT, 100).coerceIn(80, 140),
        )
    }

    fun isEnabled(context: Context): Boolean = load(context).enabled

    fun setEnabled(context: Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_ENABLED, enabled)
            .apply()
    }

    fun saveCalibration(context: Context, offsetXdp: Int, offsetYdp: Int, scalePct: Int) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putInt(KEY_OFFSET_X, offsetXdp.coerceIn(-80, 80))
            .putInt(KEY_OFFSET_Y, offsetYdp.coerceIn(-20, 60))
            .putInt(KEY_SCALE_PCT, scalePct.coerceIn(80, 140))
            .apply()
    }
}
