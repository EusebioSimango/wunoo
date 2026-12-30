package app.wunoo.device

import app.wunoo.say
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.opengl.Matrix
import android.os.Handler
import android.util.Log
import android.util.Range
import android.util.Size
import android.view.OrientationEventListener
import app.wunoo.mine
import java.util.concurrent.Executor
import kotlin.math.abs
import kotlin.math.min

/**
 * What a camera of this phone sees, in the shape that calls have, and upright however the phone
 * is held. All of it belongs to the thread of [handler].
 */
class Camera(private val c: Context, private val handler: Handler, front: Boolean, private val failed: (String) -> Unit) : Stage {
    private val manager = c.getSystemService(CameraManager::class.java)
    private val here = Executor { handler.post(it) }
    private var painter: Painter? = null
    private var device: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var wishes: CaptureRequest.Builder? = null
    /** Counts how often one was opened: an answer may come when it is no longer wanted. */
    private var turn = 0

    /** The one on the side of the display. */
    @Volatile var front = front
        private set

    /** What it sees while the phone is held the usual way, in pixels. */
    private var natural = 3 to 4
    /** Quarters of a turn to the right that the phone is held away from that. */
    private var held = 0
    private var zooms = Range(1f, 1f)
    private var zoom = 1f
    /** See [Heat]. */
    private var heat = Heat.COOL
    private var rates = emptyList<Range<Int>>()

    private val turning = object : OrientationEventListener(c) {
        override fun onOrientationChanged(degrees: Int) {
            // Lying flat it has none.
            if (degrees == ORIENTATION_UNKNOWN) return
            val near = (degrees + 45) / 90 % 4
            val off = abs((degrees - near * 90 + 180).mod(360) - 180)
            // Not to and fro if it is held in between.
            if (off < 32) handler.post { if (near != held) turned(near) }
        }
    }

    override val film get() = true

    override fun size() = SIZES[heat]

    override fun calm(heat: Int) {
        if (heat == this.heat) return
        this.heat = heat
        wishes?.set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, often() ?: return)
        look()
    }

    override fun resize(width: Int, height: Int) = Unit

    override fun open(on: Painter, width: Int, height: Int) {
        painter = on
        turning.enable()
        begin()
    }

    override fun close() {
        turning.disable()
        end()
        painter = null
    }

    /** The one on the other side. */
    fun swap() = handler.post {
        if (painter == null || find(!front) == null) return@post
        front = !front
        end()
        begin()
    }

    fun zoom(by: Float) = handler.post {
        val now = (zoom * by).coerceIn(zooms.lower, zooms.upper)
        if (now == zoom) return@post
        zoom = now
        wishes?.set(CaptureRequest.CONTROL_ZOOM_RATIO, zoom)
        look()
    }

    private fun find(front: Boolean) = manager.cameraIdList.firstOrNull {
        val about = manager.getCameraCharacteristics(it)
        val able = about[CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES] ?: intArrayOf()
        about[CameraCharacteristics.LENS_FACING] == (if (front) CameraMetadata.LENS_FACING_FRONT else CameraMetadata.LENS_FACING_BACK) &&
            CameraMetadata.REQUEST_AVAILABLE_CAPABILITIES_BACKWARD_COMPATIBLE in able
    }

    @SuppressLint("MissingPermission") // Nobody gets here without it.
    private fun begin() {
        val n = ++turn
        val on = painter ?: return
        attempt {
            val id = find(front) ?: find(!front)?.also { front = !front } ?: return failed(say("This {} has no camera for that", mine))
            val about = manager.getCameraCharacteristics(id)
            val size = best(about)
            on.source = size.width to size.height
            val across = (about[CameraCharacteristics.SENSOR_ORIENTATION] ?: 90) % 180 == 0
            natural = if (across) size.width to size.height else size.height to size.width
            zooms = about[CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE] ?: Range(1f, 1f)
            zoom = 1f
            turned(held)
            manager.openCamera(id, here, object : CameraDevice.StateCallback() {
                override fun onOpened(d: CameraDevice) {
                    if (n != turn) return d.close()
                    device = d
                    see(d, about, on, n)
                }

                override fun onDisconnected(d: CameraDevice) {
                    d.close()
                    if (n == turn) failed(say("Another app took the camera"))
                }

                override fun onError(d: CameraDevice, error: Int) {
                    d.close()
                    Log.w("wunoo", "the camera failed: $error")
                    if (n == turn) failed(
                        when (error) {
                            ERROR_CAMERA_IN_USE, ERROR_MAX_CAMERAS_IN_USE -> say("Another app uses the camera")
                            ERROR_CAMERA_DISABLED -> say("This {} does not allow the camera to be used now", mine)
                            else -> say("The camera does not work right now")
                        },
                    )
                }
            })
        }
    }

    private fun see(d: CameraDevice, about: CameraCharacteristics, on: Painter, n: Int) = attempt {
        d.createCaptureSession(
            SessionConfiguration(
                SessionConfiguration.SESSION_REGULAR, listOf(OutputConfiguration(on.surface)), here,
                object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(s: CameraCaptureSession) {
                        if (n != turn) return
                        session = s
                        attempt {
                            // Meant for what is seen at once.
                            wishes = d.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                                addTarget(on.surface)
                                rates = about[CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES].orEmpty().toList()
                                often()?.let { set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, it) }
                                val sharp = about[CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES] ?: intArrayOf()
                                if (CameraMetadata.CONTROL_AF_MODE_CONTINUOUS_VIDEO in sharp)
                                    set(CaptureRequest.CONTROL_AF_MODE, CameraMetadata.CONTROL_AF_MODE_CONTINUOUS_VIDEO)
                            }
                        }
                        look()
                    }

                    override fun onConfigureFailed(s: CameraCaptureSession) {
                        if (n == turn) failed(say("The camera does not work right now"))
                    }
                },
            ),
        )
    }

    private fun look() = attempt { wishes?.let { session?.setRepeatingRequest(it.build(), null, handler) } }

    private fun end() {
        turn++
        session = null
        wishes = null
        device?.close()
        device = null
    }

    private inline fun attempt(what: () -> Unit) {
        runCatching(what).onFailure {
            Log.w("wunoo", "cannot use the camera", it)
            failed(say("The camera does not work right now"))
        }
    }

    /** Puts the part that is seen in its place. */
    private fun turned(to: Int) {
        held = to
        val on = painter ?: return
        val part = part(natural, held, SIZES[0])
        // It comes as in a mirror, which only whoever looks at oneself expects.
        on.part = if (front) FloatArray(16).also { Matrix.multiplyMM(it, 0, part, 0, Painter.FLIP, 0) } else part
        on.flipped = front
    }

    /** How many a second, fewer if the phone is warm. In the dark, fewer of them show more. */
    private fun often(): Range<Int>? {
        val most = rates.map { it.upper }.filter { it <= RATES[heat] }.maxOrNull() ?: rates.minOfOrNull { it.upper }
        val all = rates.filter { it.upper == most }
        return all.filter { it.lower >= 15 }.minByOrNull { it.lower } ?: all.maxByOrNull { it.lower }
    }

    companion object {
        // By [Heat], all in the same shape. The first is what calls have, and all that they pass on.
        private val SIZES = listOf(1280 to 720, 1280 to 720, 1024 to 576, 768 to 432)
        private val RATES = listOf(30, 24, 15, 10)

        /** Which cameras there are does not change. */
        fun any(c: Context) = c.packageManager.hasSystemFeature(android.content.pm.PackageManager.FEATURE_CAMERA_ANY)

        /**
         * All that the chip sees, not only a wide part of it, so that enough is left if the phone
         * is held upright.
         */
        private fun best(about: CameraCharacteristics): Size {
            val map = about[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]!!
            val all = map.getOutputSizes(SurfaceTexture::class.java).toList()
            val fast = all.filter { map.getOutputMinFrameDuration(SurfaceTexture::class.java, it) <= 34_000_000 }.ifEmpty { all }
            val near = compareBy<Size> { abs(it.height - 1080) }
            return fast.filter { it.width * 3 == it.height * 4 && it.height in 720..1536 }.minWithOrNull(near)
                ?: fast.filter { it.width > it.height }.minWithOrNull(near) ?: fast.first()
        }

        /**
         * Where on what is seen, of [whole] size while the phone is held the usual way, each place
         * of an upright picture is that has the shape of [shape] and is as large as fits. The phone
         * is [held] so many quarters of a turn to the right. For both, 0 is at the lower left and
         * 1 at the upper right.
         */
        fun part(whole: Pair<Int, Int>, held: Int, shape: Pair<Int, Int>): FloatArray {
            val (w, h) = whole.first.toFloat() to whole.second.toFloat()
            val (across, up) = shape.first.toFloat() to shape.second.toFloat()
            val by = if (held % 2 == 0) min(w / across, h / up) else min(h / across, w / up)
            // Where right and up are on the phone, as it is held.
            val (cos, sin) = listOf(1f to 0f, 0f to 1f, -1f to 0f, 0f to -1f)[held]
            val (a, b) = across * by * cos / w to -up * by * sin / w
            val (d, e) = across * by * sin / h to up * by * cos / h
            return floatArrayOf(
                a, d, 0f, 0f,
                b, e, 0f, 0f,
                0f, 0f, 1f, 0f,
                .5f - (a + b) / 2, .5f - (d + e) / 2, 0f, 1f,
            )
        }
    }
}
