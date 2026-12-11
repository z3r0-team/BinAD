package com.binnn.bad

import android.Manifest
import android.app.DownloadManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.MediaScannerConnection
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.P) {
      val perm = Manifest.permission.WRITE_EXTERNAL_STORAGE
      if (ContextCompat.checkSelfPermission(this, perm) != PackageManager.PERMISSION_GRANTED) {
        ActivityCompat.requestPermissions(this, arrayOf(perm), 1001)
      }
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webView.addJavascriptInterface(BadAndroidBridge(this), "BaDAndroid")
  }
}

class BadAndroidBridge(private val ctx: Context) {
  private fun guessMime(fileName: String): String {
    return when (fileName.substringAfterLast('.', "").lowercase()) {
      "wav" -> "audio/wav"
      "mp3" -> "audio/mpeg"
      "ogg" -> "audio/ogg"
      "m3u8" -> "audio/x-mpegurl"
      "txt" -> "text/plain"
      else -> "application/octet-stream"
    }
  }

  /**
   * Publishes a downloaded audio file or error log directly into Android public Download/BaD/<subdir>/
   * using MediaStore.Downloads on Android 10-15 (zero permissions required) or public Downloads on Android 7-9.
   */
  @JavascriptInterface
  fun exportToDownloads(localPath: String, relativeSubdir: String): String {
    val src = File(localPath)
    if (!src.exists() || !src.isFile) return ""

    val cleanSub = relativeSubdir.trim().trim('/').replace('\\', '/')
    val fileName = src.name
    val mime = guessMime(fileName)

    return try {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val relPath = if (cleanSub.isEmpty()) "Download/BaD" else "Download/BaD/$cleanSub"
        val values = ContentValues().apply {
          put(MediaStore.MediaColumns.DISPLAY_NAME, fileName)
          put(MediaStore.MediaColumns.MIME_TYPE, mime)
          put(MediaStore.MediaColumns.RELATIVE_PATH, relPath)
          put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val resolver = ctx.contentResolver
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
          ?: return ""
        resolver.openOutputStream(uri)?.use { out ->
          FileInputStream(src).use { input ->
            input.copyTo(out, 64 * 1024)
          }
        }
        val doneValues = ContentValues().apply {
          put(MediaStore.MediaColumns.IS_PENDING, 0)
        }
        resolver.update(uri, doneValues, null, null)
        "$relPath/$fileName"
      } else {
        @Suppress("DEPRECATION")
        val dlRoot = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        val targetDir = if (cleanSub.isEmpty()) File(dlRoot, "BaD") else File(File(dlRoot, "BaD"), cleanSub)
        targetDir.mkdirs()
        val dest = File(targetDir, fileName)
        FileInputStream(src).use { input ->
          FileOutputStream(dest).use { out ->
            input.copyTo(out, 64 * 1024)
          }
        }
        MediaScannerConnection.scanFile(ctx, arrayOf(dest.absolutePath), arrayOf(mime), null)
        "Download/BaD/$cleanSub/$fileName"
      }
    } catch (_: Exception) {
      ""
    }
  }

  @JavascriptInterface
  fun openDownloadsFolder(): Boolean {
    return try {
      val intent = Intent(DownloadManager.ACTION_VIEW_DOWNLOADS).apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      ctx.startActivity(intent)
      true
    } catch (_: Exception) {
      false
    }
  }

  @JavascriptInterface
  fun shareFile(localPath: String): Boolean {
    return try {
      val file = File(localPath)
      if (!file.exists() || !file.isFile) return false
      val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.fileprovider", file)
      val intent = Intent(Intent.ACTION_SEND).apply {
        type = guessMime(file.name)
        putExtra(Intent.EXTRA_STREAM, uri)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      }
      val chooser = Intent.createChooser(intent, "Share ${file.name}").apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      ctx.startActivity(chooser)
      true
    } catch (_: Exception) {
      false
    }
  }
}
