plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.rishibhati.intermux.testcaller"
    compileSdk = 37

    defaultConfig {
        applicationId = "io.github.rishibhati.intermux.testcaller"
        minSdk = 29
        targetSdk = 37
        versionCode = 1
        versionName = "1"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// Debug builds only.
androidComponents {
    beforeVariants(selector().withBuildType("release")) { it.enable = false }
}
