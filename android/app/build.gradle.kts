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

// The Go engine is optional at build time: with libs/engine.aar the app uses GoEngine, without it
// (or with -Pintermux.noEngine=true) it builds against the stub in src/engineNone.
val engineAar = file("libs/engine.aar")
val useRealEngine = engineAar.exists() && !providers.gradleProperty("intermux.noEngine").isPresent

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
        versionCode = 30000
        versionName = sharedVersion
    }

    sourceSets {
        getByName("main") {
            val engineDir = if (useRealEngine) "src/engineReal/java" else "src/engineNone/java"
            java.directories.add(engineDir)
            kotlin.directories.add(engineDir)
        }
    }

    splits {
        abi {
            isEnable = true
            reset()
            if (gradle.startParameter.taskNames.any { it.contains("Release", ignoreCase = true) }) {
                include("arm64-v8a")
            } else {
                include("arm64-v8a", "x86_64")
            }
            isUniversalApk = false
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
        release {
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

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        jniLibs {
            // Compressed native libraries keep the APK small.
            useLegacyPackaging = true
        }
    }

    lint {
        abortOnError = true
        warningsAsErrors = false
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
    testImplementation("junit:junit:4.13.2")
    // org.json for JVM unit tests only (the framework's copy is a stub off-device).
    testImplementation("org.json:json:20240303")
}
