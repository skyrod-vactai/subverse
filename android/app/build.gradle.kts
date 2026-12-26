import java.io.FileInputStream
import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "org.skyrod.subverse"
    compileSdk = 35

    defaultConfig {
        applicationId = "org.skyrod.subverse"
        minSdk = 29
        targetSdk = 34
        versionCode = 2
        versionName = "1.1.0"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        val syncedAbis = (project.findProperty("abis") as String?)
            ?.split(",")
            ?.map { it.trim() }
            ?.filter { it.isNotEmpty() }
            ?: listOf("arm64-v8a", "x86_64").filter {
                file("src/main/jniLibs/$it/libsubverse_core.so").exists()
            }.ifEmpty { listOf("arm64-v8a") }

        ndk {
            abiFilters += syncedAbis
        }
    }

    val keystorePropsFile = rootProject.file("keystore.properties")
    val keystoreProps = Properties().apply {
        if (keystorePropsFile.isFile) {
            FileInputStream(keystorePropsFile).use { load(it) }
        }
    }
    val releaseStorePath = keystoreProps.getProperty("storeFile")
        ?: System.getenv("SUBVERSE_KEYSTORE_FILE")
    val hasReleaseKeystore =
        !releaseStorePath.isNullOrBlank() && rootProject.file(releaseStorePath).isFile

    signingConfigs {
        if (hasReleaseKeystore) {
            create("release") {
                storeFile = rootProject.file(releaseStorePath!!)
                storePassword = keystoreProps.getProperty("storePassword")
                    ?: System.getenv("SUBVERSE_KEYSTORE_PASSWORD")
                keyAlias = keystoreProps.getProperty("keyAlias")
                    ?: System.getenv("SUBVERSE_KEY_ALIAS")
                keyPassword = keystoreProps.getProperty("keyPassword")
                    ?: System.getenv("SUBVERSE_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Use persistent multi-machine release keystore when android/keystore.properties
            // (or SUBVERSE_KEYSTORE_FILE) is configured; otherwise fall back to the local debug
            // keystore so single-machine installRelease upgrades in place without wiping subverse.db.
            signingConfig = if (hasReleaseKeystore) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }
    kotlinOptions {
        jvmTarget = "11"
    }
    buildFeatures {
        compose = true
    }
}

dependencies {
    val composeBom = platform(libs.androidx.compose.bom)
    implementation(composeBom)

    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.material3)
    // Core Material icons (~40 icons); the 10 extra filled icons live in SubverseExtendedIcons.kt
    // to avoid pulling ~53 MiB of unused icon DEX into every debug APK.
    implementation("androidx.compose.material:material-icons-core")

    // Required by UniFFI-generated Kotlin JNA bindings (5.17+ aligns libjnidispatch.so for 16 KB pages)
    implementation("net.java.dev.jna:jna:5.18.1@aar")

    // 16 KB RELRO-aligned native library (overrides transitive 1.0.1 from Compose BOM)
    implementation("androidx.graphics:graphics-path:1.1.0")

    // 100% FOSS / Play-Services-free CameraX + ZXing QR generation & scanning
    val cameraxVersion = "1.5.2"
    implementation("androidx.camera:camera-core:$cameraxVersion")
    implementation("androidx.camera:camera-camera2:$cameraxVersion")
    implementation("androidx.camera:camera-lifecycle:$cameraxVersion")
    implementation("androidx.camera:camera-view:$cameraxVersion")
    implementation("com.google.zxing:core:3.5.3")

    // Official Jetpack Media3 ExoPlayer + ByteArrayDataSource + FlacExtractor (Apache-2.0, pure Java)
    val media3Version = "1.8.1"
    implementation("androidx.media3:media3-exoplayer:$media3Version")

    testImplementation(libs.junit)
    androidTestImplementation(libs.androidx.junit)
    androidTestImplementation(libs.androidx.espresso.core)
    androidTestImplementation(composeBom)
    androidTestImplementation(libs.androidx.ui.test.junit4)
    debugImplementation(libs.androidx.compose.ui.tooling)
    debugImplementation(libs.androidx.ui.test.manifest)
}
