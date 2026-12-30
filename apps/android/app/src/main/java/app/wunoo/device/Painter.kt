package app.wunoo.device

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.opengl.GLES30
import android.opengl.Matrix
import android.os.Handler
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Stands between a display, or a camera, and an encoder. The display draws whenever it wants to,
 * and the encoder gets the newest picture when there is room for it, as often as it takes. All of
 * it belongs to the thread of [handler].
 */
class Painter(width: Int, height: Int, private val handler: Handler, private val onNew: () -> Unit) {
    private val display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY).also {
        val v = IntArray(2)
        check(EGL14.eglInitialize(it, v, 0, v, 1)) { "no graphics" }
    }
    private val config = run {
        val want = intArrayOf(
            EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_WINDOW_BIT or EGL14.EGL_PBUFFER_BIT,
            EGLExt.EGL_RECORDABLE_ANDROID, 1, EGL14.EGL_NONE,
        )
        val (found, n) = arrayOfNulls<EGLConfig>(1) to IntArray(1)
        check(EGL14.eglChooseConfig(display, want, 0, found, 0, 1, n, 0) && n[0] > 0) { "no way to draw for video" }
        found[0]!!
    }
    /** The third version if there is one: it can say later what it has seen. */
    private var third = true
    private val context = context(3).takeIf { it != EGL14.EGL_NO_CONTEXT } ?: context(2).also { third = false }
    /** For when there is no encoder. */
    private val nowhere = EGL14.eglCreatePbufferSurface(
        display, config, intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0,
    )
    private var target = nowhere
    private var current = EGL14.EGL_NO_SURFACE
    private var size = width to height
    private var closed = false

    private val program: Int
    private val far: Int
    private val texture = IntArray(1)
    private val turn = FloatArray(16)
    private val whole = FloatArray(16)
    private val picture: SurfaceTexture

    /** The size of what comes, if it is not that of the video. */
    var source: Pair<Int, Int>? = null
        set(s) {
            field = s
            (s ?: size).let { picture.setDefaultBufferSize(it.first, it.second) }
        }

    /** Which part of it the video shows, and which way round: where in it each place is. */
    var part: FloatArray? = null

    /** Where the display draws. */
    val surface: Surface

    init {
        on(nowhere)
        program = program(COPY)
        far = program(FAR)
        GLES20.glGenTextures(1, texture, 0)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texture[0])
        for (p in listOf(GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_TEXTURE_MAG_FILTER))
            GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, p, GLES20.GL_LINEAR)
        for (p in listOf(GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_TEXTURE_WRAP_T))
            GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, p, GLES20.GL_CLAMP_TO_EDGE)
        picture = SurfaceTexture(texture[0])
        picture.setDefaultBufferSize(width, height)
        picture.setOnFrameAvailableListener({
            if (!closed) {
                // At once, so that the display never waits for us.
                on(target)
                picture.updateTexImage()
                looked = false
                if (third) look()
                onNew()
                mirror?.draw()
            }
        }, handler)
        surface = Surface(picture)
    }

    private fun context(version: Int) = EGL14.eglCreateContext(
        display, config, EGL14.EGL_NO_CONTEXT, intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, version, EGL14.EGL_NONE), 0,
    )

    private fun program(draws: String): Int {
        val p = GLES20.glCreateProgram()
        for ((kind, text) in listOf(GLES20.GL_VERTEX_SHADER to PLACE, GLES20.GL_FRAGMENT_SHADER to draws)) {
            val s = GLES20.glCreateShader(kind)
            GLES20.glShaderSource(s, text)
            GLES20.glCompileShader(s)
            GLES20.glAttachShader(p, s)
            GLES20.glDeleteShader(s)
        }
        // The same place for both.
        GLES20.glBindAttribLocation(p, 0, "at")
        GLES20.glLinkProgram(p)
        val ok = IntArray(1).also { GLES20.glGetProgramiv(p, GLES20.GL_LINK_STATUS, it, 0) }
        check(ok[0] != 0) { "cannot draw for video: ${GLES20.glGetProgramInfoLog(p)}" }
        return p
    }

    private fun on(s: EGLSurface) {
        if (s == current) return
        check(EGL14.eglMakeCurrent(display, s, s, context)) { "cannot draw: ${EGL14.eglGetError()}" }
        current = s
    }

    /** Draws for this encoder from now on. */
    fun paintOn(encoder: Surface, width: Int, height: Int) {
        val old = target
        target = EGL14.eglCreateWindowSurface(display, config, encoder, intArrayOf(EGL14.EGL_NONE), 0)
        check(target != EGL14.EGL_NO_SURFACE) { "the encoder takes no pictures" }
        on(target)
        if (old != nowhere) EGL14.eglDestroySurface(display, old)
        size = width to height
        looked = false
        if (source == null) picture.setDefaultBufferSize(width, height)
    }

    /**
     * Gives the encoder what the display has drawn last. [half]: only into the upper left quarter,
     * with nothing around it.
     */
    fun paint(nanos: Long, half: Boolean) {
        on(target)
        val (w, h) = size
        GLES20.glViewport(0, 0, w, h)
        if (half) {
            GLES20.glClearColor(0f, 0f, 0f, 1f)
            GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT)
            GLES20.glViewport(0, h - h / 2, w / 2, h / 2)
        }
        draw(program, part)
        EGLExt.eglPresentationTimeANDROID(display, target, nanos)
        check(EGL14.eglSwapBuffers(display, target)) { "the encoder took no picture: ${EGL14.eglGetError()}" }
    }

    private fun draw(program: Int, part: FloatArray?) {
        GLES20.glUseProgram(program)
        picture.getTransformMatrix(turn)
        part?.let {
            Matrix.multiplyMM(whole, 0, turn, 0, it, 0)
            whole.copyInto(turn)
        }
        GLES20.glUniformMatrix4fv(GLES20.glGetUniformLocation(program, "turn"), 1, false, turn, 0)
        GLES20.glEnableVertexAttribArray(0)
        GLES20.glVertexAttribPointer(0, 2, GLES20.GL_FLOAT, false, 0, CORNERS)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
    }

    // The same on a page of this phone, for whoever holds it.

    private inner class Mirror(on: Surface) {
        private val window = EGL14.eglCreateWindowSurface(display, config, on, intArrayOf(EGL14.EGL_NONE), 0)

        /** As in a mirror if [flipped]: so one is used to see oneself. */
        var flipped = false

        fun draw() {
            if (window == EGL14.EGL_NO_SURFACE) return
            on(window)
            // The video does not wait for the display.
            EGL14.eglSwapInterval(display, 0)
            val (w, h) = listOf(EGL14.EGL_WIDTH, EGL14.EGL_HEIGHT).map { k ->
                IntArray(1).also { EGL14.eglQuerySurface(display, window, k, it, 0) }[0]
            }
            GLES20.glViewport(0, 0, w, h)
            val p = part
            draw(program, if (flipped && p != null) FloatArray(16).also { Matrix.multiplyMM(it, 0, p, 0, FLIP, 0) } else p)
            EGL14.eglSwapBuffers(display, window)
        }

        fun close() {
            on(target)
            if (window != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(display, window)
        }
    }

    private var mirror: Mirror? = null

    var flipped = false
        set(f) {
            field = f
            mirror?.flipped = f
        }

    /** Shows there what the video shows, too. */
    fun mirrorOn(s: Surface?) {
        mirror?.close()
        mirror = s?.takeIf { it.isValid }?.let { Mirror(it) }?.also { it.flipped = flipped }
    }

    // What is on the picture, seen from far away.

    /** A texture, what draws on it, and where its numbers go. */
    private val seen = IntArray(3)
    private var seats = 0
    private var looked = false

    /** Pairs of lines that [sight] begins with. */
    val lines get() = size.second / 2

    /** Begins to find that out. It takes some milliseconds, but nothing has to wait for it. */
    private fun look() {
        val (across, down) = size.first / 2 to lines
        if (seats != down + across) seat(down + across)
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, seen[1])
        GLES20.glUseProgram(far)
        val sideways = GLES20.glGetUniformLocation(far, "sideways")
        GLES20.glUniform1f(sideways, 0f)
        GLES20.glViewport(0, 0, 2, down)
        draw(far, part)
        GLES20.glUniform1f(sideways, 1f)
        GLES20.glViewport(0, down, 2, across)
        draw(far, part)
        if (third) {
            GLES20.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, seen[2])
            GLES30.glReadPixels(0, 0, 2, seats, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, 0)
            GLES20.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, 0)
            GLES20.glFlush()
        }
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0)
        looked = true
    }

    /** How bright what the display has drawn last is, for `Show.turn`: eight bytes for each pair of lines, then for each pair of columns. */
    fun sight(): ByteArray {
        on(target)
        if (!looked) look()
        val all = ByteArray(seats * 8)
        if (third) {
            GLES20.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, seen[2])
            val b = GLES30.glMapBufferRange(GLES30.GL_PIXEL_PACK_BUFFER, 0, all.size, GLES30.GL_MAP_READ_BIT)
            (b as? ByteBuffer)?.get(all)
            GLES30.glUnmapBuffer(GLES30.GL_PIXEL_PACK_BUFFER)
            GLES20.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, 0)
        } else {
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, seen[1])
            GLES20.glReadPixels(0, 0, 2, seats, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, ByteBuffer.wrap(all))
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0)
        }
        return all
    }

    /** A place for so many of them. */
    private fun seat(n: Int) {
        seats = n
        if (seen[0] == 0) {
            GLES20.glGenTextures(1, seen, 0)
            GLES20.glGenFramebuffers(1, seen, 1)
            GLES20.glGenBuffers(1, seen, 2)
        }
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, seen[0])
        GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, 2, n, 0, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null)
        for (p in listOf(GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_TEXTURE_MAG_FILTER))
            GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, p, GLES20.GL_NEAREST)
        for (p in listOf(GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_TEXTURE_WRAP_T))
            GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, p, GLES20.GL_CLAMP_TO_EDGE)
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, 0)
        if (third) {
            GLES20.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, seen[2])
            GLES20.glBufferData(GLES30.GL_PIXEL_PACK_BUFFER, n * 8, null, GLES30.GL_STREAM_READ)
            GLES20.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, 0)
        }
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, seen[1])
        GLES20.glFramebufferTexture2D(GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0, GLES20.GL_TEXTURE_2D, seen[0], 0)
        val s = GLES20.glCheckFramebufferStatus(GLES20.GL_FRAMEBUFFER)
        check(s == GLES20.GL_FRAMEBUFFER_COMPLETE) { "cannot look at what moves: $s" }
    }

    fun close() {
        if (closed) return
        closed = true
        mirrorOn(null)
        surface.release()
        picture.release()
        EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
        if (target != nowhere) EGL14.eglDestroySurface(display, target)
        EGL14.eglDestroySurface(display, nowhere)
        EGL14.eglDestroyContext(display, context)
        EGL14.eglReleaseThread()
    }

    companion object {
        /** Left is right. */
        val FLIP = floatArrayOf(-1f, 0f, 0f, 0f, 0f, 1f, 0f, 0f, 0f, 0f, 1f, 0f, 1f, 0f, 0f, 1f)

        private val CORNERS = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer().apply {
            put(floatArrayOf(-1f, -1f, 1f, -1f, -1f, 1f, 1f, 1f)).position(0)
        }
        private const val PLACE = """
            attribute vec2 at; uniform mat4 turn; varying highp vec2 from; varying highp vec2 on;
            void main() { gl_Position = vec4(at, 0.0, 1.0); on = at * 0.5 + 0.5; from = (turn * vec4(on, 0.0, 1.0)).xy; }"""
        private const val COPY = """
            #extension GL_OES_EGL_image_external : require
            precision mediump float; varying highp vec2 from; uniform samplerExternalOES what;
            void main() { gl_FragColor = vec4(texture2D(what, from).rgb, 1.0); }"""
        /** Two dots for each pair, with four strips in each of them. */
        private const val FAR = """
            #extension GL_OES_EGL_image_external : require
            precision highp float; varying highp vec2 on; uniform samplerExternalOES what; uniform mat4 turn; uniform float sideways;
            float strip(float n) {
                float sum = 0.0;
                for (int i = 0; i < 16; i++) {
                    float across = (n + (float(i) + 0.5) / 16.0) / 8.0;
                    vec2 p = sideways > 0.5 ? vec2(on.y, 1.0 - across) : vec2(across, 1.0 - on.y);
                    sum += dot(texture2D(what, (turn * vec4(p, 0.0, 1.0)).xy).rgb, vec3(0.2126, 0.7152, 0.0722));
                }
                return sum / 16.0;
            }
            void main() {
                float n = floor(on.x * 2.0) * 4.0;
                gl_FragColor = vec4(strip(n), strip(n + 1.0), strip(n + 2.0), strip(n + 3.0));
            }"""
    }
}
