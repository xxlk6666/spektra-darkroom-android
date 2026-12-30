package com.lumi400.camera.storage

import android.content.ContentValues
import android.content.Context
import android.graphics.*
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.exifinterface.media.ExifInterface
import com.lumi400.camera.engine.CameraLensInfo
import com.lumi400.camera.engine.LightTablePhoto
import com.lumi400.camera.engine.LumiEngine
import com.lumi400.camera.engine.LumiRecipe
import com.lumi400.camera.engine.RawCaptureMeta
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.text.SimpleDateFormat
import java.util.*

class LightTableRepository(private val context: Context) {

    val rootDir: File = File(context.filesDir, "lighttable").apply { mkdirs() }
    private val indexFile: File = File(rootDir, "index.json")

    fun createPhotoSlot(id: String): PhotoSlotPaths {
        val dir = File(rootDir, id).apply { mkdirs() }
        return PhotoSlotPaths(
            dir = dir,
            rawFile = File(dir, "negative.dng"),
            mergedLrawFile = File(dir, "proraw_merged.lraw"),
            fallbackJpegFile = File(dir, "source.jpg"),
            metaFile = File(dir, "capture.meta.json"),
            developedFile = File(dir, "print.jpg"),
            thumbFile = File(dir, "thumb_pos.jpg"),
            negThumbFile = File(dir, "thumb_neg.jpg")
        )
    }

    suspend fun loadPhotos(): List<LightTablePhoto> = withContext(Dispatchers.IO) {
        if (!indexFile.exists()) return@withContext emptyList()
        runCatching {
            val raw = indexFile.readText()
            LumiEngine.json.decodeFromString<List<LightTablePhoto>>(raw)
                .sortedByDescending { it.timestampMs }
        }.getOrElse { emptyList() }
    }

    suspend fun savePhotos(photos: List<LightTablePhoto>) = withContext(Dispatchers.IO) {
        runCatching {
            val tmp = File(rootDir, "index.json.tmp")
            tmp.writeText(LumiEngine.json.encodeToString(photos))
            tmp.renameTo(indexFile)
        }
    }

    suspend fun deletePhoto(photo: LightTablePhoto, current: List<LightTablePhoto>): List<LightTablePhoto> =
        withContext(Dispatchers.IO) {
            File(rootDir, photo.id).deleteRecursively()
            val updated = current.filterNot { it.id == photo.id }
            savePhotos(updated)
            updated
        }

    /** Copy an external DNG (e.g., OPPO Find X8 Master Mode RAW / RAW MAX) or image into Light Table. */
    suspend fun copyExternalUriToSlot(uri: Uri, slot: PhotoSlotPaths): Pair<File, String> =
        withContext(Dispatchers.IO) {
            val displayName = queryDisplayName(uri) ?: "imported.dng"
            val ext = displayName.substringAfterLast('.', "dng").lowercase(Locale.ROOT)
            val dest = File(slot.dir, "source.$ext")
            context.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(dest).use { output ->
                    input.copyTo(output, bufferSize = 65536)
                }
            } ?: error("无法读取所选文件")
            val sourceTag = if (ext == "dng") "IMPORTED_DNG" else "IMPORTED_IMG"
            dest to sourceTag
        }

    /** Stamp real optical EXIF camera/lens/exposure/ISO & film stock metadata onto a developed JPEG. */
    suspend fun stampExifMetadata(
        jpegFile: File,
        meta: RawCaptureMeta,
        lens: CameraLensInfo?,
        recipe: LumiRecipe
    ) = withContext(Dispatchers.IO) {
        if (!jpegFile.exists()) return@withContext
        runCatching {
            val exif = ExifInterface(jpegFile.absolutePath)
            val nowStr = SimpleDateFormat("yyyy:MM:dd HH:mm:ss", Locale.US).format(Date())
            exif.setAttribute(ExifInterface.TAG_MAKE, Build.MANUFACTURER)
            exif.setAttribute(ExifInterface.TAG_MODEL, Build.MODEL)
            exif.setAttribute(ExifInterface.TAG_SOFTWARE, "Lumi 400 Master Optical v0.5 (${recipe.filmStock})")
            exif.setAttribute(ExifInterface.TAG_DATETIME_ORIGINAL, nowStr)
            exif.setAttribute(ExifInterface.TAG_DATETIME_DIGITIZED, nowStr)
            exif.setAttribute(ExifInterface.TAG_PHOTOGRAPHIC_SENSITIVITY, meta.iso.coerceAtLeast(25).toString())
            val expSec = (meta.exposureNs.coerceAtLeast(1000L) / 1_000_000_000.0)
            exif.setAttribute(ExifInterface.TAG_EXPOSURE_TIME, "%.6f".format(Locale.US, expSec))
            if (lens != null) {
                val fNum = (lens.focalLengthMm * 100f).toInt().coerceAtLeast(100)
                exif.setAttribute(ExifInterface.TAG_FOCAL_LENGTH, "$fNum/100")
                exif.setAttribute(
                    ExifInterface.TAG_FOCAL_LENGTH_IN_35MM_FILM,
                    (lens.equivalent35mm * meta.digitalZoom).toInt().coerceIn(10, 600).toString()
                )
            }
            exif.setAttribute(
                ExifInterface.TAG_IMAGE_DESCRIPTION,
                "Film: ${recipe.filmStock} | Paper: ${recipe.paperStock} | ProPhoto Spectral Darkroom"
            )
            exif.saveAttributes()
        }
    }

    /** Save any developed image file (JPEG / PNG / 16-bit TIFF) to system Gallery under DCIM/Lumi400. */
    suspend fun saveFileToGallery(
        sourceFile: File,
        displayName: String,
        mimeType: String
    ): Result<Uri> = withContext(Dispatchers.IO) {
        runCatching {
            val values = ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, displayName)
                put(MediaStore.Images.Media.MIME_TYPE, mimeType)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    put(MediaStore.Images.Media.RELATIVE_PATH, "DCIM/Lumi400")
                    put(MediaStore.Images.Media.IS_PENDING, 1)
                }
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
                ?: error("无法创建相册条目")
            resolver.openOutputStream(uri)?.use { out ->
                FileInputStream(sourceFile).use { input ->
                    input.copyTo(out, bufferSize = 65536)
                }
            } ?: error("无法写入相册文件")
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val done = ContentValues().apply {
                    put(MediaStore.Images.Media.IS_PENDING, 0)
                }
                resolver.update(uri, done, null, null)
            }
            uri
        }
    }

    /** Export an authentic darkroom Contact Sheet (联系表) with sprocket holes & frame numbers. */
    suspend fun exportContactSheetToGallery(
        photos: List<LightTablePhoto>,
        filmLabel: String
    ): Result<Uri> = withContext(Dispatchers.IO) {
        runCatching {
            require(photos.isNotEmpty()) { "请先选择至少一张照片" }
            val cols = if (photos.size <= 4) 2 else 3
            val rows = (photos.size + cols - 1) / cols
            val cellW = 760
            val cellH = 620
            val padX = 72
            val padTop = 180
            val padBottom = 110
            val gapX = 48
            val gapY = 84

            val sheetW = padX * 2 + cols * cellW + (cols - 1) * gapX
            val sheetH = padTop + padBottom + rows * cellH + (rows - 1) * gapY

            val bmp = Bitmap.createBitmap(sheetW, sheetH, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(bmp)
            canvas.drawColor(Color.parseColor("#0D0C0B"))

            val headerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = Color.parseColor("#E8A24A")
                textSize = 44f
                typeface = Typeface.MONOSPACE
                letterSpacing = 0.14f
            }
            val subPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = Color.parseColor("#8C8275")
                textSize = 26f
                typeface = Typeface.MONOSPACE
            }
            val sprocketPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = Color.parseColor("#1E1B18")
            }
            val frameBorderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = Color.parseColor("#2A2520")
                style = Paint.Style.STROKE
                strokeWidth = 3f
            }

            val dateStr = SimpleDateFormat("yyyy.MM.dd", Locale.CHINA).format(Date())
            canvas.drawText("LUMI 400 · CONTACT SHEET", padX.toFloat(), 86f, headerPaint)
            canvas.drawText(
                "$filmLabel  ·  ${photos.size} FRAMES  ·  $dateStr",
                padX.toFloat(),
                132f,
                subPaint
            )

            // Draw subtle film sprocket perforations along top & bottom edges of each strip row
            for (r in 0 until rows) {
                val stripTop = padTop + r * (cellH + gapY)
                var sx = padX
                while (sx < sheetW - padX) {
                    canvas.drawRoundRect(
                        RectF(sx.toFloat(), (stripTop - 28).toFloat(), (sx + 26).toFloat(), (stripTop - 10).toFloat()),
                        4f, 4f, sprocketPaint
                    )
                    sx += 52
                }
            }

            photos.forEachIndexed { idx, photo ->
                val col = idx % cols
                val row = idx / cols
                val left = padX + col * (cellW + gapX)
                val top = padTop + row * (cellH + gapY)

                val imgFile = File(photo.thumbPath).takeIf { it.exists() }
                    ?: File(photo.developedPath).takeIf { it.exists() }
                val frameRect = RectF(left.toFloat(), top.toFloat(), (left + cellW).toFloat(), (top + cellH).toFloat())
                canvas.drawRect(frameRect, Paint().apply { color = Color.parseColor("#151311") })

                if (imgFile != null) {
                    val decoded = BitmapFactory.decodeFile(imgFile.absolutePath)
                    if (decoded != null) {
                        val dst = fitInsideRect(decoded.width, decoded.height, frameRect, 14f)
                        canvas.drawBitmap(decoded, null, dst, Paint(Paint.FILTER_BITMAP_FLAG))
                        decoded.recycle()
                    }
                }
                canvas.drawRect(frameRect, frameBorderPaint)

                val frameNo = "%02dA".format(idx + 1)
                canvas.drawText(
                    "$frameNo   ${photo.recipe.filmStock.uppercase(Locale.ROOT).replace('_', ' ')}",
                    left.toFloat(),
                    (top + cellH + 34).toFloat(),
                    subPaint
                )
            }

            val tmpFile = File(context.cacheDir, "contact_sheet_${System.currentTimeMillis()}.jpg")
            FileOutputStream(tmpFile).use { fos ->
                bmp.compress(Bitmap.CompressFormat.JPEG, 94, fos)
            }
            bmp.recycle()

            val name = "LUMI400_CONTACT_${SimpleDateFormat("yyyyMMdd_HHmmss", Locale.US).format(Date())}.jpg"
            val uri = saveFileToGallery(tmpFile, name, "image/jpeg").getOrThrow()
            tmpFile.delete()
            uri
        }
    }

    private fun fitInsideRect(srcW: Int, srcH: Int, bounds: RectF, padding: Float): RectF {
        val availW = bounds.width() - padding * 2
        val availH = bounds.height() - padding * 2
        val scale = minOf(availW / srcW.coerceAtLeast(1), availH / srcH.coerceAtLeast(1))
        val w = srcW * scale
        val h = srcH * scale
        val cx = bounds.centerX()
        val cy = bounds.centerY()
        return RectF(cx - w / 2f, cy - h / 2f, cx + w / 2f, cy + h / 2f)
    }

    private fun queryDisplayName(uri: Uri): String? {
        return runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) cursor.getString(0) else null
                }
        }.getOrNull()
    }
}

data class PhotoSlotPaths(
    val dir: File,
    val rawFile: File,
    val mergedLrawFile: File,
    val fallbackJpegFile: File,
    val metaFile: File,
    val developedFile: File,
    val thumbFile: File,
    val negThumbFile: File
)
