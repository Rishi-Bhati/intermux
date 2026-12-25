import java.util.Properties

plugins {
    id("com.android.application")
}

// The app version follows the shared InterMux version in rust/intermux-ui/Cargo.toml.
val sharedVersion: String = run {
    val manifest = rootDir.resolve("../rust/intermux-ui/Cargo.toml")
    val line = manifest.takeIf { it.isFile }?.readLines()?.firstOrNull { it.trim().startsWith("version") }
    Regex("\"([^\"]+)\"").find(line ?: "")?.groupValues?.get(1) ?: "3.0.0-beta.2.1"
}

// Android test builds of one shared version: raise it for every APK that leaves this machine.
// It becomes the version code (30000 + it) and the "+a<n>" suffix of the version name.
val androidBuild = 3

// The Go engine is optional at build time: with libs/engine.aar the app uses GoEngine, without it
// (or with -Pintermux.noEngine=true) it builds against the stub in src/engineNone.
val engineAar = file("libs/engine.aar")
val useRealEngine = engineAar.exists() && !providers.gradleProperty("intermux.noEngine").isPresent

// Only for android/screens/vpn_takeover.py: the debug app once more under another id, so that the
// emulator has a second real VPN app. Never shipped: release builds refuse it.
val secondApp = providers.gradleProperty("intermux.secondApp").isPresent

val signingProps = Properties().apply {
    val f = rootProject.file("signing.properties")
    if (f.isFile) f.inputStream().use { load(it) }
}

android {
    namespace = "io.github.rishibhati.intermux"
    compileSdk = 37

    defaultConfig {
        applicationId = "io.github.rishibhati.intermux"
        minSdk = 29
        targetSdk = 37
        versionCode = 30000 + androidBuild
        versionName = "$sharedVersion+a$androidBuild"
    }

    sourceSets {
        getByName("main") {
            val engineDir = if (useRealEngine) "src/engineReal/java" else "src/engineNone/java"
            java.directories.add(engineDir)
            kotlin.directories.add(engineDir)
        }
    }

    signingConfigs {
        if (signingProps.containsKey("storeFile")) {
            create("release") {
                storeFile = rootProject.file(signingProps.getProperty("storeFile"))
                storePassword = signingProps.getProperty("storePassword")
                keyAlias = signingProps.getProperty("keyAlias")
                keyPassword = signingProps.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        debug {
            if (secondApp) applicationIdSuffix = ".second"
            // The emulator is x86_64; phones are arm64.
            ndk { abiFilters += setOf("arm64-v8a", "x86_64") }
        }
        release {
            check(!secondApp || gradle.startParameter.taskNames.none { "release" in it.lowercase() }) {
                "intermux.secondApp is for debug builds only"
            }
            ndk { abiFilters += setOf("arm64-v8a") }
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            // Without a release key the APK is signed with the debug key so it still installs for tests.
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    androidResources {
        // The app is English only for now; this drops the libraries' translations (owner decision
        // 2026-12-07). Add locales here when the app itself is translated.
        localeFilters += "en"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        resources {
            // Compiler metadata that the app never reads at run time.
            excludes += setOf("kotlin/**", "**/*.kotlin_builtins", "DebugProbesKt.bin", "META-INF/*.kotlin_module", "META-INF/*.version")
        }
        jniLibs {
            // Compressed native libraries keep the APK small.
            useLegacyPackaging = true
        }
    }

    lint {
        abortOnError = true
        warningsAsErrors = false
        // The debug screen is throwaway; @RequiresApi is not used (framework-first code).
        disable += setOf("SetTextI18n", "UseRequiresApi", "NewerVersionAvailable", "GradleDependency")
        checkReleaseBuilds = true
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

dependencies {
    if (useRealEngine) {
        implementation(files(engineAar))
    }
    // Home-screen widgets: the list backport for Android 10 and 11 (RemoteCollectionItems).
    implementation("androidx.core:core-remoteviews:1.1.0")
    // The optional Material You look (owner decision 2026-12-07). The InterMux look uses framework views only.
    implementation("com.google.android.material:material:1.14.0")
    testImplementation("junit:junit:4.13.2")
    // org.json for JVM unit tests only (the framework's copy is a stub off-device).
    testImplementation("org.json:json:20240303")
}
