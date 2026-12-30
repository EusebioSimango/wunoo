package app.wunoo.device

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import kotlin.math.max
import kotlin.math.min
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * How warm this phone is. To film, to send that and to be the hotspot for it is a lot at once. When
 * it gets too hot, the system ends what it likes, and the hotspot is among the first: then all links
 * are gone. So whatever makes it warm does less before that.
 */
object Heat {
    const val COOL = 0
    const val WARM = 1
    const val HOT = 2
    /** The system will do something about it any moment. */
    const val TOO_HOT = 3

    /** 1 is where Android slows everything down. Each tenth less is three degrees less. */
    private val STEPS = floatArrayOf(.80f, .87f, .94f)
    private const val DEGREE = 1 / 30f
    private const val EVERY = 5_000L

    private val _level = MutableStateFlow(COOL)
    val level: StateFlow<Int> = _level

    /** It charges, which warms it, too. */
    @Volatile var plugged = false
        private set

    /** Keeps [level] right until it is cancelled. */
    suspend fun watch(c: Context) {
        while (true) {
            look(c)
            delay(EVERY)
        }
    }

    /** What [level] was is from the last time that somebody needed to know. */
    fun look(c: Context) {
        val (now, warmth) = _level.value to warmth(c)
        val next = step(now, warmth)
        if (next != now) Log.i("wunoo", "heat: $now to $next, at $warmth")
        _level.value = next
    }

    /** Not to and fro: it has to be a degree cooler before that counts. */
    fun step(now: Int, warmth: Float): Int {
        val up = STEPS.count { warmth >= it }
        return if (up >= now) up else min(now, STEPS.count { warmth >= it - DEGREE })
    }

    /** The last answer, as Android does not give one twice in a second. And when that was. */
    private var shell = 0f
    private var told = 0L

    private fun warmth(c: Context): Float {
        val power = c.getSystemService(PowerManager::class.java)
        // As it is going to be in ten seconds. Not all phones know that.
        val (now, soon) = SystemClock.elapsedRealtime() to power.getThermalHeadroom(10)
        if (!soon.isNaN()) told = now
        shell = if (!soon.isNaN()) soon else if (now - told < 2 * EVERY) shell else 0f
        // Some never tell this by themselves, others tell nothing else.
        val said = when (power.currentThermalStatus) {
            PowerManager.THERMAL_STATUS_NONE -> 0f
            PowerManager.THERMAL_STATUS_LIGHT -> STEPS[0]
            PowerManager.THERMAL_STATUS_MODERATE -> STEPS[1]
            else -> STEPS[2]
        }
        val battery = c.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        plugged = battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0
        // It is cooler than what is around it.
        val inside = STEPS[1] + ((battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0) ?: 0) / 10f - 43) * DEGREE
        return max(max(shell, said), inside)
    }
}
