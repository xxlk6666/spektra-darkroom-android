package com.lumi400.camera.storage

import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

data class DiscoveredDng(
    val mediaId: Long,
    val uri: Uri,
    val displayName: String,
    val dateAddedSec: Long
)

/**
 * Discovers newly captured `.dng` files from OPPO Native Camera (Master Mode RAW / RAW MAX)
 * in `DCIM/Camera` without touching `DCIM/Lumi400`, enabling seamless "shoot in OPPO Master Mode,
 * auto-develop in Lumi 400" workflow.
 */
class NativeDngScanner(private val context: Context) {

    private val prefs = context.getSharedPreferences("lumi_master_dng_sync", Context.MODE_PRIVATE)
    private val keyImportedIds = "imported_media_ids"
    private val keyLastSyncSec = "last_sync_sec"

    fun hasSyncedBefore(): Boolean = prefs.contains(keyLastSyncSec)

    fun markImported(mediaId: Long, dateAddedSec: Long) {
        val existing = prefs.getStringSet(keyImportedIds, emptySet())?.toMutableSet() ?: mutableSetOf()
        existing.add(mediaId.toString())
        // Keep set bounded to latest 500 IDs
        val trimmed = if (existing.size > 500) existing.toList().takeLast(500).toSet() else existing
        val prevSec = prefs.getLong(keyLastSyncSec, 0L)
        prefs.edit()
            .putStringSet(keyImportedIds, trimmed)
            .putLong(keyLastSyncSec, maxOf(prevSec, dateAddedSec))
            .apply()
    }

    /**
     * Find new OPPO Master Mode `.dng` files not yet imported.
     * On manual sync (`includeRecentIfFirst = true`), pulls up to the latest 3 DNGs from the
     * last 48 hours if this is the very first sync so the user gets immediate results.
     */
    suspend fun findNewMasterModeDngs(
        maxBatch: Int = 5,
        includeRecentOnFirstSync: Boolean = true
    ): List<DiscoveredDng> = withContext(Dispatchers.IO) {
        val importedIds = prefs.getStringSet(keyImportedIds, emptySet()).orEmpty()
        val nowSec = System.currentTimeMillis() / 1000L
        val isFirst = !hasSyncedBefore()
        val minDateSec = if (isFirst) {
            if (includeRecentOnFirstSync) nowSec - 48L * 3600L else nowSec - 10L
        } else {
            (prefs.getLong(keyLastSyncSec, nowSec) - 60L).coerceAtLeast(0L)
        }

        val results = linkedMapOf<Long, DiscoveredDng>()

        fun queryUri(collection: Uri) {
            val projection = mutableListOf(
                MediaStore.MediaColumns._ID,
                MediaStore.MediaColumns.DISPLAY_NAME,
                MediaStore.MediaColumns.DATE_ADDED
            )
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                projection.add(MediaStore.MediaColumns.RELATIVE_PATH)
            }

            val selection =
                "(${MediaStore.MediaColumns.DISPLAY_NAME} LIKE ? OR ${MediaStore.MediaColumns.DISPLAY_NAME} LIKE ? OR ${MediaStore.MediaColumns.MIME_TYPE} = ?) AND ${MediaStore.MediaColumns.DATE_ADDED} >= ?"
            val args = arrayOf("%.dng", "%.DNG", "image/x-adobe-dng", minDateSec.toString())
            val sortOrder = "${MediaStore.MediaColumns.DATE_ADDED} DESC"

            runCatching {
                context.contentResolver.query(
                    collection,
                    projection.toTypedArray(),
                    selection,
                    args,
                    sortOrder
                )?.use { cursor ->
                    val idCol = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns._ID)
                    val nameCol = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.DISPLAY_NAME)
                    val dateCol = cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_ADDED)
                    val relCol = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        cursor.getColumnIndex(MediaStore.MediaColumns.RELATIVE_PATH)
                    } else -1

                    while (cursor.moveToNext() && results.size < maxBatch) {
                        val id = cursor.getLong(idCol)
                        if (id.toString() in importedIds || results.containsKey(id)) continue

                        val name = cursor.getString(nameCol) ?: continue
                        val relPath = if (relCol >= 0) cursor.getString(relCol).orEmpty() else ""
                        // Ignore anything inside our own output folder
                        if (relPath.contains("Lumi400", ignoreCase = true)) continue

                        val dateSec = cursor.getLong(dateCol)
                        val itemUri = ContentUris.withAppendedId(collection, id)
                        results[id] = DiscoveredDng(id, itemUri, name, dateSec)
                    }
                }
            }
        }

        queryUri(MediaStore.Images.Media.EXTERNAL_CONTENT_URI)
        if (results.size < maxBatch) {
            queryUri(MediaStore.Files.getContentUri("external"))
        }

        if (isFirst && results.isEmpty()) {
            prefs.edit().putLong(keyLastSyncSec, nowSec).apply()
        }

        val limit = if (isFirst) minOf(maxBatch, 3) else maxBatch
        results.values.take(limit)
    }

    companion object {
        /** Open OPPO Find X8's native camera app (which remembers Master Mode RAW / RAW MAX). */
        fun launchNativeCamera(context: Context): Boolean {
            val pm = context.packageManager
            val oppoPackages = listOf("com.oplus.camera", "com.oppo.camera")
            for (pkg in oppoPackages) {
                val intent = pm.getLaunchIntentForPackage(pkg)
                if (intent != null) {
                    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    runCatching {
                        context.startActivity(intent)
                        return true
                    }
                }
            }
            val fallback = Intent(MediaStore.INTENT_ACTION_STILL_IMAGE_CAMERA).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            return runCatching {
                context.startActivity(fallback)
                true
            }.getOrDefault(false)
        }
    }
}
