plugins {
    kotlin("multiplatform")
    id("com.android.kotlin.multiplatform.library")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jetbrains.compose")
}

kotlin {
    jvmToolchain(21)

    androidLibrary {
        namespace = "com.novaclash.shared"
        compileSdk = 37
        minSdk = 26
        androidResources.enable = true
    }

    wasmJs {
        outputModuleName = "composeApp"
        browser {
            commonWebpackConfig {
                outputFileName = "composeApp.js"
            }
        }
        binaries.executable()
    }

    sourceSets {
        commonMain.dependencies {
            implementation("org.jetbrains.compose.components:components-resources:1.13.0")
            implementation("org.jetbrains.compose.foundation:foundation:1.13.0")
            implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.13.0")
            for (artifact in listOf("miuix-ui", "miuix-preference", "miuix-icons-symbol", "miuix-squircle", "miuix-glass", "miuix-blur")) {
                implementation("top.yukonga.miuix.kmp:$artifact:0.9.5-rc06")
            }
        }
        androidMain.dependencies {
            implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
            implementation("org.yaml:snakeyaml:2.3")
            implementation("org.mozilla:rhino:1.7.15")
            implementation("androidx.navigationevent:navigationevent-compose:1.2.0")
            implementation("top.yukonga.miuix.kmp:miuix-nav:0.9.5-rc06")
        }
        wasmJsMain.dependencies {
            npm("yaml", "2.9.1")
        }
    }
}

compose.resources {
    generateResClass = always
    packageOfResClass = "novaclash.resources"
}
