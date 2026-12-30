package com.lumi400.camera.engine

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ColorSpace
import android.util.Log
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.Executors

object LumiEngine {
    private const val TAG = "LumiEngine"
    private const val ASSET_VERSION = "spektrafilm-v1"

    val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    // Serialize native calls cleanly so cached Vulkan pipelines and linear RAW cache
    // are never contended across threads.
    private val engineDispatcher = Executors.newSingleThreadExecutor { r ->
        Thread(r, "LumiNativeEngine").apply { priority = Thread.NORM_PRIORITY + 1 }
    }.asCoroutineDispatcher()

    @Volatile
    private var loadedLib = false

    @Volatile
    private var initialized = false

    @Volatile
    var backendInfo: String = "正在初始化物理暗房引擎..."
        private set

    init {
        try {
            System.loadLibrary("lumi_engine")
            loadedLib = true
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to load liblumi_engine.so", t)
            backendInfo = "引擎加载失败: ${t.message}"
        }
    }

    private external fun nativeInit(dataDir: String): String
    private external fun nativeGetBackendInfo(): String
    private external fun nativeGetPresetsJson(): String
    private external fun nativeGeneratePreviewLut(recipeJson: String, lutSize: Int): ByteArray?
    private external fun nativeDevelopRawCapture(
        rawBytes: ByteArray,
        metaJson: String,
        recipeJson: String,
        outJpegPath: String,
        outThumbPath: String,
        outNegThumbPath: String
    ): String

    private external fun nativeDevelopFileToBundle(
        inputPath: String,
        metaPath: String,
        recipeJson: String,
        outJpegPath: String,
        outThumbPath: String,
        outNegThumbPath: String
    ): String

    private external fun nativeDevelopFilePreview(
        inputPath: String,
        metaPath: String,
        recipeJson: String,
        maxDim: Int
    ): ByteArray?

    private external fun nativeDevelopFileExport(
        inputPath: String,
        metaPath: String,
        recipeJson: String,
        outputPath: String,
        format: String
    ): String

    private external fun nativeBurstBegin(
        width: Int,
        height: Int,
        cfaPattern: Int,
        whiteLevel: Float
    ): String

    private external fun nativeBurstAddFrame(
        rawBytes: ByteArray,
        rowStride: Int,
        exposureNs: Long,
        iso: Int,
        postRawBoost: Float,
        blackLevel: FloatArray,
        noiseS: Float,
        noiseO: Float,
        isBracket: Boolean
    ): Int

    private external fun nativeBurstAbort()

    private external fun nativeBurstFinishAndDevelop(
        metaJson: String,
        recipeJson: String,
        outLrawPath: String,
        outJpegPath: String,
        outThumbPath: String,
        outNegThumbPath: String
    ): String

    suspend fun ensureInitialized(context: Context): Result<String> = withContext(engineDispatcher) {
        if (!loadedLib) {
            return@withContext Result.failure(IllegalStateException("Native engine library missing"))
        }
        if (initialized) {
            return@withContext Result.success(backendInfo)
        }
        runCatching {
            val dataDir = extractSpektrafilmAssets(context)
            val res = nativeInit(dataDir.absolutePath)
            if (res.startsWith("OK:")) {
                backendInfo = res.removePrefix("OK:")
                initialized = true
                Log.i(TAG, "LumiEngine initialized: $backendInfo")
                backendInfo
            } else {
                val err = res.removePrefix("ERR:")
                backendInfo = "初始化错误: $err"
                throw IllegalStateException(err)
            }
        }
    }

    suspend fun getPresets(): List<FilmPreset> = withContext(engineDispatcher) {
        if (!loadedLib) return@withContext emptyList()
        runCatching {
            val raw = nativeGetPresetsJson()
            json.decodeFromString<List<FilmPreset>>(raw)
        }.getOrElse { emptyList() }
    }

    suspend fun generatePreviewLut(recipe: LumiRecipe, size: Int = 17): ByteArray? =
        withContext(engineDispatcher) {
            if (!initialized) return@withContext null
            val rj = json.encodeToString(recipe)
            nativeGeneratePreviewLut(rj, size)
        }

    suspend fun developRawCapture(
        rawBytes: ByteArray,
        meta: RawCaptureMeta,
        recipe: LumiRecipe,
        outJpegPath: String,
        outThumbPath: String,
        outNegThumbPath: String
    ): Result<Pair<Int, Int>> = withContext(engineDispatcher) {
        if (!initialized) return@withContext Result.failure(IllegalStateException("Engine not initialized"))
        val mj = json.encodeToString(meta)
        val rj = json.encodeToString(recipe)
        parseDimResult(
            nativeDevelopRawCapture(
                rawBytes,
                mj,
                rj,
                outJpegPath,
                outThumbPath,
                outNegThumbPath
            )
        )
    }

    suspend fun developFileToBundle(
        inputPath: String,
        metaPath: String,
        recipe: LumiRecipe,
        outJpegPath: String,
        outThumbPath: String,
        outNegThumbPath: String
    ): Result<Pair<Int, Int>> = withContext(engineDispatcher) {
        if (!initialized) return@withContext Result.failure(IllegalStateException("Engine not initialized"))
        val rj = json.encodeToString(recipe)
        parseDimResult(
            nativeDevelopFileToBundle(
                inputPath,
                metaPath,
                rj,
                outJpegPath,
                outThumbPath,
                outNegThumbPath
            )
        )
    }

    suspend fun developFilePreview(
        inputPath: String,
        metaPath: String,
        recipe: LumiRecipe,
        maxDim: Int = 1080
    ): Bitmap? = withContext(engineDispatcher) {
        if (!initialized) return@withContext null
        val rj = json.encodeToString(recipe)
        val packed = nativeDevelopFilePreview(inputPath, metaPath, rj, maxDim) ?: return@withContext null
        if (packed.size < 8) return@withContext null
        val header = ByteBuffer.wrap(packed, 0, 8).order(ByteOrder.LITTLE_ENDIAN)
        val w = header.int
        val h = header.int
        if (w <= 0 || h <= 0 || packed.size < 8 + w * h * 4) return@withContext null
        val cs = if (recipe.displayP3) {
            ColorSpace.get(ColorSpace.Named.DISPLAY_P3)
        } else {
            ColorSpace.get(ColorSpace.Named.SRGB)
        }
        val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888, true, cs)
        val pixelBuf = ByteBuffer.wrap(packed, 8, w * h * 4)
        bmp.copyPixelsFromBuffer(pixelBuf)
        bmp
    }

    suspend fun developFileExport(
        inputPath: String,
        metaPath: String,
        recipe: LumiRecipe,
        outputPath: String,
        format: String
    ): Result<Pair<Int, Int>> = withContext(engineDispatcher) {
        if (!initialized) return@withContext Result.failure(IllegalStateException("Engine not initialized"))
        val rj = json.encodeToString(recipe)
        parseDimResult(
            nativeDevelopFileExport(inputPath, metaPath, rj, outputPath, format)
        )
    }

    /** Direct streaming burst intake called on Camera2's single background HandlerThread. */
    fun burstBeginDirect(width: Int, height: Int, cfaPattern: Int, whiteLevel: Float): Boolean {
        if (!initialized) return false
        return nativeBurstBegin(width, height, cfaPattern, whiteLevel) == "OK"
    }

    fun burstAddFrameDirect(
        rawBytes: ByteArray,
        rowStride: Int,
        exposureNs: Long,
        iso: Int,
        postRawBoost: Float,
        blackLevel: FloatArray,
        noiseS: Float,
        noiseO: Float,
        isBracket: Boolean
    ): Int {
        if (!initialized) return -1
        return nativeBurstAddFrame(
            rawBytes,
            rowStride,
            exposureNs,
            iso,
            postRawBoost,
            blackLevel,
            noiseS,
            noiseO,
            isBracket
        )
    }

    fun burstAbortDirect() {
        if (initialized) nativeBurstAbort()
    }

    data class BurstDevelopOutcome(
        val width: Int,
        val height: Int,
        val normalFrames: Int,
        val bracketFrames: Int
    )

    suspend fun burstFinishAndDevelop(
        meta: RawCaptureMeta,
        recipe: LumiRecipe,
        outLrawPath: String,
        outJpegPath: String,
        outThumbPath: String,
        outNegThumbPath: String
    ): Result<BurstDevelopOutcome> = withContext(engineDispatcher) {
        if (!initialized) return@withContext Result.failure(IllegalStateException("Engine not initialized"))
        val mj = json.encodeToString(meta)
        val rj = json.encodeToString(recipe)
        val res = nativeBurstFinishAndDevelop(
            mj,
            rj,
            outLrawPath,
            outJpegPath,
            outThumbPath,
            outNegThumbPath
        )
        if (res.startsWith("OK:")) {
            // Format: "OK:<w>x<h>:<n_norm>+<n_br>"
            val body = res.removePrefix("OK:")
            val parts = body.split(":")
            val dims = parts.getOrNull(0)?.split("x").orEmpty()
            val counts = parts.getOrNull(1)?.split("+").orEmpty()
            Result.success(
                BurstDevelopOutcome(
                    width = dims.getOrNull(0)?.toIntOrNull() ?: 0,
                    height = dims.getOrNull(1)?.toIntOrNull() ?: 0,
                    normalFrames = counts.getOrNull(0)?.toIntOrNull() ?: 1,
                    bracketFrames = counts.getOrNull(1)?.toIntOrNull() ?: 0
                )
            )
        } else {
            Result.failure(IllegalStateException(res.removePrefix("ERR:")))
        }
    }

    private fun parseDimResult(res: String): Result<Pair<Int, Int>> {
        return if (res.startsWith("OK:")) {
            val parts = res.removePrefix("OK:").split("x")
            val w = parts.getOrNull(0)?.toIntOrNull() ?: 0
            val h = parts.getOrNull(1)?.toIntOrNull() ?: 0
            Result.success(w to h)
        } else {
            Result.failure(IllegalStateException(res.removePrefix("ERR:")))
        }
    }

    private fun extractSpektrafilmAssets(context: Context): File {
        val targetRoot = File(context.filesDir, "spektrafilm")
        val marker = File(targetRoot, ".version")
        if (marker.exists() && marker.readText().trim() == ASSET_VERSION) {
            return targetRoot
        }
        targetRoot.mkdirs()
        copyAssetTree(context, "spektrafilm", targetRoot)
        marker.writeText(ASSET_VERSION)
        return targetRoot
    }

    private fun copyAssetTree(context: Context, assetPath: String, outDir: File) {
        val children = context.assets.list(assetPath) ?: return
        if (children.isEmpty()) {
            // Leaf file
            outDir.parentFile?.mkdirs()
            context.assets.open(assetPath).use { input ->
                FileOutputStream(outDir).use { output ->
                    input.copyTo(output, bufferSize = 65536)
                }
            }
        } else {
            outDir.mkdirs()
            for (child in children) {
                copyAssetTree(context, "$assetPath/$child", File(outDir, child))
            }
        }
    }
}
