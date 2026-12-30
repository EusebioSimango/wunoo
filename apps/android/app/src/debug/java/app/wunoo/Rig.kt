package app.wunoo

import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.GLES20
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import app.wunoo.device.Painter
import app.wunoo.device.Sees
import app.wunoo.device.Stage
import app.wunoo.device.Video
import java.io.DataOutputStream
import java.io.RandomAccessFile
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.channels.FileChannel
import java.util.concurrent.locks.LockSupport
import kotlin.concurrent.thread
import kotlin.math.min
import kotlin.math.pow
import uniffi.wunoo.DeviceKind
import uniffi.wunoo.Event
import uniffi.wunoo.EventSink
import uniffi.wunoo.Msg
import uniffi.wunoo.Node
import uniffi.wunoo.NodeConfig
import uniffi.wunoo.enableLogging

/**
 * Shows a page that it scrolls itself, to measure on real phones what the app does: the same
 * code, but it needs neither the app nor anybody who agrees, as it takes nothing from the phone
 * but its encoder and its radio. Only in debug builds, see `scripts/rig.sh`.
 *
 * It is a device of its own, with a name and pairings that are gone with its folder. It pairs
 * with the one device that has the name `peer`, and shows it that page without asking.
 */
object Rig {
    @JvmStatic
    fun main(args: Array<String>) {
        val o = args.associate { it.substringBefore('=') to it.substringAfter('=') }
        val home = o["home"] ?: "/data/local/tmp/wunoo-rig"
        val peer = o["peer"] ?: "Desk a"
        Looper.prepareMainLooper()
        enableLogging(true)
        val handler = HandlerThread("screen", Process.THREAD_PRIORITY_DISPLAY).run { start(); Handler(looper) }
        lateinit var node: Node
        var video: Video? = null
        fun end() {
            video?.stop()
            video = null
        }
        node = Node.start(
            NodeConfig(
                "$home/node", "$home/files", o["name"] ?: "Rig", DeviceKind.PHONE, "Android",
                (o["port"] ?: "47600").toUShort(), false, true, false, false, false,
            ),
            object : EventSink {
                override fun onEvent(event: Event) {
                    handler.post {
                        when (event) {
                            is Event.PairCode -> node.pairConfirm(event.peer, event.name == peer)
                            is Event.PairFinished -> println("paired with ${event.name}: ${event.ok} ${event.reason}")
                            is Event.Disconnected -> end()
                            is Event.Message -> when (val m = event.msg) {
                                is Msg.ScreenAsk -> {
                                    end()
                                    val sees = Sees(m.hevc && o["hevc"] != "0", m.halves && o["halves"] != "0")
                                    println("shown to somebody: $sees")
                                    video = Video(Page("$home/page.raw", o["what"] ?: "flings"), sees, handler) { end() }
                                        .also { v -> v.start { node.showScreen(event.peer, m.id, false, it) } }
                                }
                                is Msg.ScreenEnd -> end()
                                else -> {}
                            }
                            else -> {}
                        }
                    }
                }
            },
        )
        println("ready")
        thread(isDaemon = true) { tellTime() }
        // So that nothing is left behind.
        Handler(Looper.getMainLooper()).postDelayed({ end(); System.exit(0) }, (o["seconds"] ?: "60").toLong() * 1000)
        Looper.loop()
    }
}

/** When the page began to move. */
@Volatile private var begin = 0L

/** Answers each byte with the nanoseconds since then, so that others know how old a picture is. */
private fun tellTime() {
    val s = ServerSocket(47611, 1, InetAddress.getLoopbackAddress())
    while (true) runCatching {
        s.accept().use { c ->
            c.tcpNoDelay = true
            val out = DataOutputStream(c.getOutputStream())
            while (c.getInputStream().read() >= 0) out.writeLong(System.nanoTime() - begin)
        }
    }
}

/**
 * A page, [WIDE] pixels wide as on a real screen and in raw RGBA, that somebody scrolls. Above
 * it, in black and white, is when it was drawn: how many 120ths of a second after it began, in 15
 * bits, and then whether their sum is odd.
 */
private class Page(private val file: String, private val what: String) : Stage {
    @Volatile private var ended = false

    override fun size() = 1080 to 2400

    override fun resize(width: Int, height: Int) = Unit

    override fun close() {
        ended = true
    }

    /** Which line is at the top. */
    private fun line(t: Double) = when (what) {
        // From one end to the other in 1.3 seconds, and then nothing for 0.7.
        "flings" -> {
            val (n, x) = (t / 2).toInt() to min(1.0, t % 2 / 1.3)
            val y = FAR * (1 - (1 - x).pow(3))
            val turn = n % 4
            (if (turn < 2) turn * FAR + y else (4 - turn) * FAR - y).toInt()
        }
        // A finger that moves slowly.
        "slow" -> (kotlin.math.abs(t % 8 - 4) * 1050).toInt()
        // New all the time, 30 times a second.
        "film" -> (t * 30).toInt() * 2599 % 5600
        else -> 1050
    }

    override fun open(on: Painter, width: Int, height: Int) {
        thread(name = "page", priority = Thread.MAX_PRIORITY) {
            val d = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
            val v = IntArray(2)
            EGL14.eglInitialize(d, v, 0, v, 1)
            val c = arrayOfNulls<EGLConfig>(1)
            EGL14.eglChooseConfig(d, intArrayOf(EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8, EGL14.EGL_RENDERABLE_TYPE, 4, EGL14.EGL_NONE), 0, c, 0, 1, v, 0)
            val x = EGL14.eglCreateContext(d, c[0], EGL14.EGL_NO_CONTEXT, intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0)
            val s = EGL14.eglCreateWindowSurface(d, c[0], on.surface, intArrayOf(EGL14.EGL_NONE), 0)
            check(EGL14.eglMakeCurrent(d, s, s, x)) { "cannot draw a page: ${EGL14.eglGetError()}" }
            EGL14.eglSwapInterval(d, 0)
            val lines = page()
            val shown = height * WIDE.toFloat() / width
            val place = GLES20.glGetUniformLocation(program, "place")
            begin = System.nanoTime()
            var (last, n) = -1 to 0L
            while (!ended) {
                val at = line(n / 120.0)
                if (at != last) {
                    last = at
                    GLES20.glViewport(0, 0, width, height)
                    GLES20.glUniform2f(place, at.toFloat() / lines, shown / lines)
                    GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
                    val bits = n.toInt() and 0x7fff shl 1 or (n.toInt() and 0x7fff).countOneBits() % 2
                    GLES20.glEnable(GLES20.GL_SCISSOR_TEST)
                    for (i in 0..15) {
                        val c = (bits shr 15 - i and 1).toFloat()
                        GLES20.glScissor(width * i / 16, height - height / 40, width / 16 + 1, height / 40)
                        GLES20.glClearColor(c, c, c, 1f)
                        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT)
                    }
                    GLES20.glDisable(GLES20.GL_SCISSOR_TEST)
                    if (!EGL14.eglSwapBuffers(d, s)) break
                }
                // The next one that is still to come.
                n = maxOf(n + 1, (System.nanoTime() - begin) * 120 / 1_000_000_000)
                LockSupport.parkNanos(begin + n * 1_000_000_000 / 120 - System.nanoTime())
            }
            EGL14.eglMakeCurrent(d, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
            EGL14.eglDestroySurface(d, s)
            EGL14.eglDestroyContext(d, x)
        }
    }

    private var program = 0

    /** How many lines it has. */
    private fun page(): Int {
        program = GLES20.glCreateProgram()
        for ((kind, text) in listOf(GLES20.GL_VERTEX_SHADER to PLACE, GLES20.GL_FRAGMENT_SHADER to COPY)) {
            val s = GLES20.glCreateShader(kind)
            GLES20.glShaderSource(s, text)
            GLES20.glCompileShader(s)
            GLES20.glAttachShader(program, s)
        }
        GLES20.glLinkProgram(program)
        GLES20.glUseProgram(program)
        val t = IntArray(1)
        GLES20.glGenTextures(1, t, 0)
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, t[0])
        val lines = RandomAccessFile(file, "r").use { f ->
            val n = (f.length() / 4 / WIDE).toInt()
            val b = f.channel.map(FileChannel.MapMode.READ_ONLY, 0, f.length())
            GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, WIDE, n, 0, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, b)
            n
        }
        for ((k, value) in listOf(
            GLES20.GL_TEXTURE_MIN_FILTER to GLES20.GL_LINEAR, GLES20.GL_TEXTURE_MAG_FILTER to GLES20.GL_LINEAR,
            GLES20.GL_TEXTURE_WRAP_S to GLES20.GL_CLAMP_TO_EDGE, GLES20.GL_TEXTURE_WRAP_T to GLES20.GL_CLAMP_TO_EDGE,
        )) GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, k, value)
        val at = GLES20.glGetAttribLocation(program, "at")
        GLES20.glEnableVertexAttribArray(at)
        GLES20.glVertexAttribPointer(at, 2, GLES20.GL_FLOAT, false, 0, CORNERS)
        return lines
    }

    private companion object {
        const val WIDE = 1080
        const val FAR = 2850
        val CORNERS = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer().apply {
            put(floatArrayOf(-1f, -1f, 1f, -1f, -1f, 1f, 1f, 1f)).position(0)
        }
        const val PLACE = """
            attribute vec2 at; varying highp vec2 from; uniform vec2 place;
            void main() { gl_Position = vec4(at, 0.0, 1.0); vec2 u = at * 0.5 + 0.5; from = vec2(u.x, place.x + (1.0 - u.y) * place.y); }"""
        const val COPY = """
            precision mediump float; varying highp vec2 from; uniform sampler2D what;
            void main() { gl_FragColor = vec4(texture2D(what, from).rgb, 1.0); }"""
    }
}
