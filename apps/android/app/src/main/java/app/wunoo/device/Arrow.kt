package app.wunoo.device

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The pointer of another device, above everything else on this screen. Touches go through it. It
 * may be moved from any thread.
 */
class Arrow(private val c: Context) {
    private val windows = c.getSystemService(WindowManager::class.java)
    private val dp = c.resources.displayMetrics.density
    /** Around the tip there is room for the outline. */
    private val edge = (3 * dp).toInt()

    private val view = object : View(c) {
        private val shape = Path().apply {
            // A pointer as on a computer, 24 high.
            for ((i, p) in listOf(0f to 0f, 0f to 20.5f, 4.9f to 16f, 8.1f to 23.4f, 11.6f to 21.9f, 8.4f to 14.6f, 15f to 14.2f).withIndex())
                if (i == 0) moveTo(edge + p.first * dp, edge + p.second * dp) else lineTo(edge + p.first * dp, edge + p.second * dp)
            close()
        }
        private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeJoin = Paint.Join.ROUND
        }
        private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = THERE }

        override fun onDraw(on: Canvas) {
            // Light around dark, so that it is seen on everything.
            line.color = Color.WHITE
            line.strokeWidth = 5 * dp
            on.drawPath(shape, line)
            line.color = INK
            line.strokeWidth = 2.4f * dp
            on.drawPath(shape, line)
            on.drawPath(shape, fill)
        }
    }

    private val place = LayoutParams(
        (22 * dp).toInt(), (31 * dp).toInt(), LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
        LayoutParams.FLAG_NOT_TOUCHABLE or LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_LAYOUT_IN_SCREEN or LayoutParams.FLAG_LAYOUT_NO_LIMITS,
        PixelFormat.TRANSLUCENT,
    ).apply {
        gravity = Gravity.TOP or Gravity.LEFT
        layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
        title = "Wunoo pointer"
        windowAnimations = 0
    }

    @Volatile private var x = 0
    @Volatile private var y = 0
    @Volatile private var down = false
    private val due = AtomicBoolean()
    private var there = false

    private val frame = Runnable {
        due.set(false)
        if (!there) return@Runnable
        place.x = x - edge
        place.y = y - edge
        runCatching { windows.updateViewLayout(view, place) }
        press(down)
    }

    /** Pressed, it is a little smaller. */
    private var pressed = false
    private var shrink: ValueAnimator? = null

    private fun press(on: Boolean) {
        if (on == pressed) return
        pressed = on
        shrink?.cancel()
        shrink = ValueAnimator.ofFloat(view.scaleX, if (on) .84f else 1f).setDuration(90).apply {
            addUpdateListener {
                view.scaleX = it.animatedValue as Float
                view.scaleY = view.scaleX
            }
            start()
        }
    }

    /** On the thread of the app's windows. */
    fun show(x: Int, y: Int) {
        if (there) return
        view.pivotX = edge.toFloat()
        view.pivotY = edge.toFloat()
        this.x = x
        this.y = y
        place.x = x - edge
        place.y = y - edge
        there = runCatching { windows.addView(view, place) }.onFailure { Log.w("wunoo", "the pointer is not seen here", it) }.isSuccess
    }

    fun to(x: Int, y: Int, down: Boolean) {
        this.x = x
        this.y = y
        this.down = down
        // Once for each picture is enough.
        if (due.compareAndSet(false, true)) view.post { view.postOnAnimation(frame) }
    }

    fun hide() {
        if (!there) return
        there = false
        runCatching { windows.removeViewImmediate(view) }
    }

    private companion object {
        /** The color of everything that belongs to another device. */
        const val THERE = 0xFFFFB524.toInt()
        const val INK = 0xFF2A1C00.toInt()
    }
}
