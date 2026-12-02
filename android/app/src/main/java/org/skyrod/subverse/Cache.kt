package org.skyrod.subverse

import android.content.Context
import java.io.File

class Cache(private val context: Context) {
    private val dataDir = File(context.getExternalFilesDir(null) ?: context.filesDir, "data_store")
    private val schemasDir = File(context.filesDir, "schemas")

    fun init() {
        dataDir.mkdirs()
        schemasDir.mkdirs()

        // Version-stamped stdlib cache sync so updates to kcats stdlib/dictionary propagate cleanly
        val initializedFlag = File(dataDir, ".initialized_v4")
        if (!initializedFlag.exists()) {
            copyAssetsFolder("cache", dataDir)
            initializedFlag.createNewFile()
        }

        // Always keep core graph_node JSON schemas synced (fast, ~50 KB total)
        copyAssetsFolder("schemas", schemasDir)
    }

    fun getPath(): File = dataDir

    fun getSchemasPath(): File = schemasDir

    private fun copyAssetsFolder(assetPath: String, targetDir: File) {
        targetDir.mkdirs()
        context.assets.list(assetPath)?.forEach { name ->
            val destFile = File(targetDir, name)
            destFile.parentFile?.mkdirs()
            context.assets.open("$assetPath/$name").use { input ->
                destFile.outputStream().use { output ->
                    input.copyTo(output)
                }
            }
        }
    }
}
