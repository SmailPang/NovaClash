plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "com.novaclash.app"
    compileSdk = 37

    defaultConfig {
        applicationId = "com.novaclash.app"
        minSdk = 26
        targetSdk = 35
        versionCode = 4
        versionName = "0.1.0-rc10"
        ndk {
            abiFilters += "arm64-v8a"
        }
    }

    signingConfigs {
        val ksPath = System.getenv("ANDROID_KEYSTORE_PATH")
            ?.takeIf { it.isNotBlank() }
            ?: rootProject.file("release/signing/novaclash-release.jks")
                .takeIf { it.exists() }
                ?.absolutePath
        val ksPass = System.getenv("ANDROID_KEYSTORE_PASSWORD")?.takeIf { it.isNotBlank() }
        val keyAliasVal = System.getenv("ANDROID_KEY_ALIAS")?.takeIf { it.isNotBlank() } ?: "novaclash"
        val keyPass = System.getenv("ANDROID_KEY_PASSWORD")?.takeIf { it.isNotBlank() } ?: ksPass
        if (ksPath != null && ksPass != null && keyPass != null && file(ksPath).exists()) {
            create("release") {
                storeFile = file(ksPath)
                storePassword = ksPass
                keyAlias = keyAliasVal
                keyPassword = keyPass
            }
        }
    }

    buildTypes {
        getByName("release") {
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    buildFeatures {
        compose = true
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }
}

dependencies {
    implementation(project(":composeApp"))
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.13.0")
}
