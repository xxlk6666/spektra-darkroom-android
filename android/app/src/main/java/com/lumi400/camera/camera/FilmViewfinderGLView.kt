package com.lumi400.camera.camera

import android.content.Context
import android.graphics.SurfaceTexture
import android.opengl.GLES11Ext
import android.opengl.GLES30
import android.opengl.GLSurfaceView
import android.opengl.Matrix
import android.util.Log
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import java.util.concurrent.atomic.AtomicBoolean
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10

/**
 * OpenGL ES 3.0 live viewfinder applying a real `spektrafilm-rs` 3D LUT (`GL_TEXTURE_3D`)
 * directly to the Camera2 `SurfaceTexture` at 60fps, with accurate center-crop geometry,
 * subtle analog optical vignette, and gentle live grain.
 */
class FilmViewfinderGLView(
    context: Context,
    private val onSurfaceTextureReady: (SurfaceTexture) -> Unit
) : GLSurfaceView(context) {

    private val renderer: FilmViewfinderRenderer

    init {
        setEGLContextClientVersion(3)
        renderer = FilmViewfinderRenderer(
            onFrameAvailableCallback = { requestRender() },
            onSurfaceTextureReady = onSurfaceTextureReady
        )
        setRenderer(renderer)
        renderMode = RENDERMODE_WHEN_DIRTY
    }

    fun updateLut3d(rgbaBytes: ByteArray, size: Int) {
        renderer.queueLutUpdate(rgbaBytes, size)
        requestRender()
    }

    fun setPreviewBufferAspect(bufferWidth: Int, bufferHeight: Int) {
        renderer.setCameraBufferSize(bufferWidth, bufferHeight)
        requestRender()
    }

    fun setGrainAmount(grain: Float) {
        renderer.grainAmount = grain.coerceIn(0f, 1.5f)
        requestRender()
    }

    fun setDigitalZoom(zoom: Float) {
        renderer.digitalZoom = zoom.coerceIn(1f, 10f)
        requestRender()
    }

    fun releaseSurface() {
        queueEvent { renderer.release() }
    }
}

private class FilmViewfinderRenderer(
    private val onFrameAvailableCallback: () -> Unit,
    private val onSurfaceTextureReady: (SurfaceTexture) -> Unit
) : GLSurfaceView.Renderer {

    private var program = 0
    private var oesTexId = 0
    private var lutTexId = 0
    private var surfaceTexture: SurfaceTexture? = null

    private val frameAvailable = AtomicBoolean(false)
    private val stMatrix = FloatArray(16)
    private val mvpMatrix = FloatArray(16)

    @Volatile
    private var viewWidth = 1
    @Volatile
    private var viewHeight = 1
    @Volatile
    private var camWidth = 1440
    @Volatile
    private var camHeight = 1080
    @Volatile
    var grainAmount: Float = 0.7f
    @Volatile
    var digitalZoom: Float = 1.0f

    private val lutLock = Any()
    private var pendingLutBytes: ByteArray? = null
    private var pendingLutSize: Int = 17
    private var hasLut = false
    private var frameCounter = 0f

    private var aPosition = 0
    private var aTexCoord = 0
    private var uStMatrix = 0
    private var uMvpMatrix = 0
    private var uCamTex = 0
    private var uLutTex = 0
    private var uHasLut = 0
    private var uLutSize = 0
    private var uGrain = 0
    private var uTime = 0
    private var uDigitalZoom = 0

    private val quadVertices: FloatBuffer = ByteBuffer.allocateDirect(4 * 4 * 4)
        .order(ByteOrder.nativeOrder())
        .asFloatBuffer()
        .apply {
            // x, y, u, v
            put(
                floatArrayOf(
                    -1f, -1f, 0f, 0f,
                    1f, -1f, 1f, 0f,
                    -1f, 1f, 0f, 1f,
                    1f, 1f, 1f, 1f
                )
            )
            position(0)
        }

    fun queueLutUpdate(bytes: ByteArray, size: Int) {
        synchronized(lutLock) {
            pendingLutBytes = bytes
            pendingLutSize = size
        }
    }

    fun setCameraBufferSize(w: Int, h: Int) {
        if (w > 0 && h > 0) {
            camWidth = w
            camHeight = h
        }
    }

    override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
        GLES30.glClearColor(0.043f, 0.039f, 0.035f, 1.0f)
        program = buildProgram(VERTEX_SHADER, FRAGMENT_SHADER)
        aPosition = GLES30.glGetAttribLocation(program, "aPosition")
        aTexCoord = GLES30.glGetAttribLocation(program, "aTexCoord")
        uStMatrix = GLES30.glGetUniformLocation(program, "uStMatrix")
        uMvpMatrix = GLES30.glGetUniformLocation(program, "uMvpMatrix")
        uCamTex = GLES30.glGetUniformLocation(program, "uCamTex")
        uLutTex = GLES30.glGetUniformLocation(program, "uLutTex")
        uHasLut = GLES30.glGetUniformLocation(program, "uHasLut")
        uLutSize = GLES30.glGetUniformLocation(program, "uLutSize")
        uGrain = GLES30.glGetUniformLocation(program, "uGrain")
        uTime = GLES30.glGetUniformLocation(program, "uTime")
        uDigitalZoom = GLES30.glGetUniformLocation(program, "uDigitalZoom")

        val texIds = IntArray(2)
        GLES30.glGenTextures(2, texIds, 0)
        oesTexId = texIds[0]
        lutTexId = texIds[1]

        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTexId)
        GLES30.glTexParameteri(
            GLES11Ext.GL_TEXTURE_EXTERNAL_OES,
            GLES30.GL_TEXTURE_MIN_FILTER,
            GLES30.GL_LINEAR
        )
        GLES30.glTexParameteri(
            GLES11Ext.GL_TEXTURE_EXTERNAL_OES,
            GLES30.GL_TEXTURE_MAG_FILTER,
            GLES30.GL_LINEAR
        )
        GLES30.glTexParameteri(
            GLES11Ext.GL_TEXTURE_EXTERNAL_OES,
            GLES30.GL_TEXTURE_WRAP_S,
            GLES30.GL_CLAMP_TO_EDGE
        )
        GLES30.glTexParameteri(
            GLES11Ext.GL_TEXTURE_EXTERNAL_OES,
            GLES30.GL_TEXTURE_WRAP_T,
            GLES30.GL_CLAMP_TO_EDGE
        )

        GLES30.glBindTexture(GLES30.GL_TEXTURE_3D, lutTexId)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_R, GLES30.GL_CLAMP_TO_EDGE)

        Matrix.setIdentityM(stMatrix, 0)
        Matrix.setIdentityM(mvpMatrix, 0)

        val st = SurfaceTexture(oesTexId)
        st.setOnFrameAvailableListener {
            frameAvailable.set(true)
            onFrameAvailableCallback()
        }
        surfaceTexture = st
        onSurfaceTextureReady(st)
    }

    override fun onSurfaceChanged(gl: GL10?, width: Int, height: Int) {
        viewWidth = width.coerceAtLeast(1)
        viewHeight = height.coerceAtLeast(1)
        GLES30.glViewport(0, 0, viewWidth, viewHeight)
    }

    override fun onDrawFrame(gl: GL10?) {
        GLES30.glClear(GLES30.GL_COLOR_BUFFER_BIT)
        val st = surfaceTexture ?: return

        if (frameAvailable.compareAndSet(true, false)) {
            runCatching {
                st.updateTexImage()
                st.getTransformMatrix(stMatrix)
            }
        }

        // Upload pending 3D LUT if updated by spektrafilm-rs
        var lutUpload: Pair<ByteArray, Int>? = null
        synchronized(lutLock) {
            val b = pendingLutBytes
            if (b != null) {
                lutUpload = b to pendingLutSize
                pendingLutBytes = null
            }
        }
        if (lutUpload != null) {
            val (bytes, s) = lutUpload!!
            if (bytes.size >= s * s * s * 4) {
                val buf = ByteBuffer.allocateDirect(bytes.size).order(ByteOrder.nativeOrder())
                buf.put(bytes)
                buf.position(0)
                GLES30.glBindTexture(GLES30.GL_TEXTURE_3D, lutTexId)
                GLES30.glPixelStorei(GLES30.GL_UNPACK_ALIGNMENT, 1)
                GLES30.glTexImage3D(
                    GLES30.GL_TEXTURE_3D,
                    0,
                    GLES30.GL_RGBA8,
                    s,
                    s,
                    s,
                    0,
                    GLES30.GL_RGBA,
                    GLES30.GL_UNSIGNED_BYTE,
                    buf
                )
                hasLut = true
            }
        }

        // Compute center-crop aspect ratio matrix for portrait display vs landscape camera buffer.
        // In portrait, sensor buffer (camWidth x camHeight, e.g. 1440x1080) is rotated 90 deg by
        // stMatrix, so the upright camera aspect ratio is (camHeight / camWidth) = 3/4.
        val uprightCamAspect = camHeight.toFloat() / camWidth.coerceAtLeast(1).toFloat()
        val viewAspect = viewWidth.toFloat() / viewHeight.coerceAtLeast(1).toFloat()
        Matrix.setIdentityM(mvpMatrix, 0)
        if (uprightCamAspect > viewAspect) {
            Matrix.scaleM(mvpMatrix, 0, uprightCamAspect / viewAspect, 1f, 1f)
        } else {
            Matrix.scaleM(mvpMatrix, 0, 1f, viewAspect / uprightCamAspect, 1f)
        }

        frameCounter = (frameCounter + 1f) % 1000f

        GLES30.glUseProgram(program)
        GLES30.glUniformMatrix4fv(uStMatrix, 1, false, stMatrix, 0)
        GLES30.glUniformMatrix4fv(uMvpMatrix, 1, false, mvpMatrix, 0)
        GLES30.glUniform1i(uHasLut, if (hasLut) 1 else 0)
        GLES30.glUniform1f(uLutSize, pendingLutSize.toFloat())
        GLES30.glUniform1f(uGrain, grainAmount)
        GLES30.glUniform1f(uTime, frameCounter)
        GLES30.glUniform1f(uDigitalZoom, digitalZoom.coerceIn(1f, 10f))

        GLES30.glActiveTexture(GLES30.GL_TEXTURE0)
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTexId)
        GLES30.glUniform1i(uCamTex, 0)

        GLES30.glActiveTexture(GLES30.GL_TEXTURE1)
        GLES30.glBindTexture(GLES30.GL_TEXTURE_3D, lutTexId)
        GLES30.glUniform1i(uLutTex, 1)

        quadVertices.position(0)
        GLES30.glEnableVertexAttribArray(aPosition)
        GLES30.glVertexAttribPointer(aPosition, 2, GLES30.GL_FLOAT, false, 16, quadVertices)

        quadVertices.position(2)
        GLES30.glEnableVertexAttribArray(aTexCoord)
        GLES30.glVertexAttribPointer(aTexCoord, 2, GLES30.GL_FLOAT, false, 16, quadVertices)

        GLES30.glDrawArrays(GLES30.GL_TRIANGLE_STRIP, 0, 4)

        GLES30.glDisableVertexAttribArray(aPosition)
        GLES30.glDisableVertexAttribArray(aTexCoord)
    }

    fun release() {
        surfaceTexture?.release()
        surfaceTexture = null
        if (program != 0) {
            GLES30.glDeleteProgram(program)
            program = 0
        }
    }

    private fun buildProgram(vs: String, fs: String): Int {
        val v = compileShader(GLES30.GL_VERTEX_SHADER, vs)
        val f = compileShader(GLES30.GL_FRAGMENT_SHADER, fs)
        val p = GLES30.glCreateProgram()
        GLES30.glAttachShader(p, v)
        GLES30.glAttachShader(p, f)
        GLES30.glLinkProgram(p)
        val status = IntArray(1)
        GLES30.glGetProgramiv(p, GLES30.GL_LINK_STATUS, status, 0)
        if (status[0] == 0) {
            Log.e("FilmViewfinderGL", "Link error: ${GLES30.glGetProgramInfoLog(p)}")
        }
        GLES30.glDeleteShader(v)
        GLES30.glDeleteShader(f)
        return p
    }

    private fun compileShader(type: Int, src: String): Int {
        val s = GLES30.glCreateShader(type)
        GLES30.glShaderSource(s, src)
        GLES30.glCompileShader(s)
        val status = IntArray(1)
        GLES30.glGetShaderiv(s, GLES30.GL_COMPILE_STATUS, status, 0)
        if (status[0] == 0) {
            Log.e("FilmViewfinderGL", "Shader compile error: ${GLES30.glGetShaderInfoLog(s)}")
        }
        return s
    }

    companion object {
        private const val VERTEX_SHADER = """#version 300 es
            in vec2 aPosition;
            in vec2 aTexCoord;
            uniform mat4 uStMatrix;
            uniform mat4 uMvpMatrix;
            uniform float uDigitalZoom;
            out vec2 vTexCoord;
            out vec2 vScreenUv;
            void main() {
                gl_Position = uMvpMatrix * vec4(aPosition, 0.0, 1.0);
                vec2 zoomedUv = (aTexCoord - 0.5) / max(uDigitalZoom, 1.0) + 0.5;
                vec4 tc = uStMatrix * vec4(zoomedUv, 0.0, 1.0);
                vTexCoord = tc.xy;
                vScreenUv = aTexCoord;
            }
        """

        private const val FRAGMENT_SHADER = """#version 300 es
            #extension GL_OES_EGL_image_external_essl3 : require
            precision highp float;
            precision mediump sampler3D;

            in vec2 vTexCoord;
            in vec2 vScreenUv;
            uniform samplerExternalOES uCamTex;
            uniform sampler3D uLutTex;
            uniform int uHasLut;
            uniform float uLutSize;
            uniform float uGrain;
            uniform float uTime;

            out vec4 fragColor;

            float hash12(vec2 p) {
                vec3 p3 = fract(vec3(p.xyx) * 0.1031);
                p3 += dot(p3, p3.yzx + 33.33);
                return fract((p3.x + p3.y) * p3.z);
            }

            void main() {
                vec3 rgb = texture(uCamTex, vTexCoord).rgb;
                rgb = clamp(rgb, 0.0, 1.0);

                if (uHasLut == 1) {
                    float scale = (uLutSize - 1.0) / uLutSize;
                    float offset = 0.5 / uLutSize;
                    vec3 lutCoord = rgb * scale + offset;
                    rgb = texture(uLutTex, lutCoord).rgb;
                }

                // Subtle optical analog vignette
                vec2 d = vScreenUv - 0.5;
                float vig = 1.0 - dot(d, d) * 0.28;
                rgb *= vig;

                // Subtle live preview grain (actual photo uses physical Poisson-binomial silver grain)
                if (uGrain > 0.01) {
                    float n = hash12(gl_FragCoord.xy * 0.65 + uTime) - 0.5;
                    float lum = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
                    float midWeight = 1.0 - abs(lum - 0.45) * 1.4;
                    rgb += n * (0.032 * uGrain * clamp(midWeight, 0.2, 1.0));
                }

                fragColor = vec4(clamp(rgb, 0.0, 1.0), 1.0);
            }
        """
    }
}
