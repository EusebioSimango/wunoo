package app.wunoo.device

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLExt
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.os.Handler
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Stands between a display and an encoder. The display draws whenever it wants to, and the encoder
 * gets the newest picture when there is room for it, as often as it takes. All of it belongs to
 * the thread of [handler].
 */
class Painter(width: Int, height: Int, handler: Handler, private val onNew: () -> Unit) {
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
    private val context = EGL14.eglCreateContext(
        display, config, EGL14.EGL_NO_CONTEXT, intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0,
    )
    /** For when there is no encoder. */
    private val nowhere = EGL14.eglCreatePbufferSurface(
        display, config, intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0,
    )
    private var target = nowhere
    private var size = width to height
    private var closed = false

    private val program: Int
    private val texture = IntArray(1)
    private val turn = FloatArray(16)
    private val picture: SurfaceTexture

    /** Where the display draws. */
    val surface: Surface

    init {
        on(nowhere)
        program = GLES20.glCreateProgram()
        for ((kind, text) in listOf(GLES20.GL_VERTEX_SHADER to PLACE, GLES20.GL_FRAGMENT_SHADER to COPY)) {
            val s = GLES20.glCreateShader(kind)
            GLES20.glShaderSource(s, text)
            GLES20.glCompileShader(s)
            GLES20.glAttachShader(program, s)
        }
        GLES20.glLinkProgram(program)
        val ok = IntArray(1).also { GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, it, 0) }
        check(ok[0] != 0) { "cannot draw for video: ${GLES20.glGetProgramInfoLog(program)}" }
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
                onNew()
            }
        }, handler)
        surface = Surface(picture)
    }

    private fun on(s: android.opengl.EGLSurface) =
        check(EGL14.eglMakeCurrent(display, s, s, context)) { "cannot draw: ${EGL14.eglGetError()}" }

    /** Draws for this encoder from now on. */
    fun paintOn(encoder: Surface, width: Int, height: Int) {
        val old = target
        target = EGL14.eglCreateWindowSurface(display, config, encoder, intArrayOf(EGL14.EGL_NONE), 0)
        check(target != EGL14.EGL_NO_SURFACE) { "the encoder takes no pictures" }
        on(target)
        if (old != nowhere) EGL14.eglDestroySurface(display, old)
        size = width to height
        picture.setDefaultBufferSize(width, height)
    }

    /** Gives the encoder what the display has drawn last. */
    fun paint(nanos: Long) {
        on(target)
        GLES20.glViewport(0, 0, size.first, size.second)
        GLES20.glUseProgram(program)
        picture.getTransformMatrix(turn)
        GLES20.glUniformMatrix4fv(GLES20.glGetUniformLocation(program, "turn"), 1, false, turn, 0)
        val at = GLES20.glGetAttribLocation(program, "at")
        GLES20.glEnableVertexAttribArray(at)
        GLES20.glVertexAttribPointer(at, 2, GLES20.GL_FLOAT, false, 0, CORNERS)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
        EGLExt.eglPresentationTimeANDROID(display, target, nanos)
        check(EGL14.eglSwapBuffers(display, target)) { "the encoder took no picture: ${EGL14.eglGetError()}" }
    }

    fun close() {
        if (closed) return
        closed = true
        surface.release()
        picture.release()
        EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
        if (target != nowhere) EGL14.eglDestroySurface(display, target)
        EGL14.eglDestroySurface(display, nowhere)
        EGL14.eglDestroyContext(display, context)
        EGL14.eglReleaseThread()
    }

    private companion object {
        val CORNERS = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer().apply {
            put(floatArrayOf(-1f, -1f, 1f, -1f, -1f, 1f, 1f, 1f)).position(0)
        }
        const val PLACE = """
            attribute vec2 at; uniform mat4 turn; varying vec2 from;
            void main() { gl_Position = vec4(at, 0.0, 1.0); from = (turn * vec4(at * 0.5 + 0.5, 0.0, 1.0)).xy; }"""
        const val COPY = """
            #extension GL_OES_EGL_image_external : require
            precision mediump float; varying highp vec2 from; uniform samplerExternalOES what;
            void main() { gl_FragColor = vec4(texture2D(what, from).rgb, 1.0); }"""
    }
}
