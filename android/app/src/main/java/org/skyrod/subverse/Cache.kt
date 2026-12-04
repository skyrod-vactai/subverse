package org.skyrod.subverse

import android.content.Context
import java.io.File

class Cache(private val context: Context) {
    private val dataDir = File(context.getExternalFilesDir(null) ?: context.filesDir, "data_store")
    private val schemasDir = File(context.filesDir, "schemas")

    fun init() {
        dataDir.mkdirs()
        schemasDir.mkdirs()

        // Content-stamped stdlib cache sync so any kcats stdlib update propagates automatically
        val bundledStamp = runCatching {
            context.assets.open("cache_stamp.txt").bufferedReader().use { it.readText().trim() }
        }.getOrDefault("v5")
        val stampFile = File(dataDir, ".cache_stamp")
        val currentStamp = runCatching {
            if (stampFile.exists()) stampFile.readText().trim() else ""
        }.getOrDefault("")
        if (currentStamp != bundledStamp) {
            copyAssetsFolder("cache", dataDir)
            stampFile.writeText(bundledStamp)
        }

        // Always keep core graph_node JSON schemas synced (fast, ~50 KB total)
        copyAssetsFolder("schemas", schemasDir)
    }

    fun getPath(): File = dataDir

    fun getSchemasPath(): File = schemasDir

    private fun copyAssetsFolder(assetPath: String, targetDir: File) {
        targetDir.mkdirs()
        context.assets.list(assetPath)?.forEach { name ->
            if (name.startsWith(".")) return@forEach
            val childAsset = "$assetPath/$name"
            val subEntries = context.assets.list(childAsset)
            if (!subEntries.isNullOrEmpty()) {
                copyAssetsFolder(childAsset, File(targetDir, name))
            } else {
                val destFile = File(targetDir, name)
                destFile.parentFile?.mkdirs()
                runCatching {
                    context.assets.open(childAsset).use { input ->
                        destFile.outputStream().use { output ->
                            input.copyTo(output)
                        }
                    }
                }
            }
        }
    }
}
