import java.io.File
import java.util.Properties
import java.util.zip.ZipFile
import javax.xml.parsers.DocumentBuilderFactory

plugins {
    id("com.android.application")
}

// The app version follows the shared InterMux version in rust/intermux-ui/Cargo.toml.
val sharedVersion: String = run {
    val manifest = rootDir.resolve("../rust/intermux-ui/Cargo.toml")
    val line = manifest.takeIf { it.isFile }?.readLines()?.firstOrNull { it.trim().startsWith("version") }
    Regex("\"([^\"]+)\"").find(line ?: "")?.groupValues?.get(1) ?: "3.0.0-rc.1"
}

// Android test builds of one shared version: raise it for every APK that leaves this machine.
// It becomes the version code (30000 + it) and the "+a<n>" suffix of the version name.
val androidBuild = 4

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
        versionCode = 30000 + androidBuild
        versionName = "$sharedVersion+a$androidBuild"
    }

    sourceSets {
        getByName("main") {
            val engineDir = if (useRealEngine) "src/engineReal/java" else "src/engineNone/java"
            java.directories.add(engineDir)
            kotlin.directories.add(engineDir)
            // The mailing-list client, copied from Bydel at a fixed commit (see its README).
            kotlin.directories.add("../third_party/bydel-client/src")
            assets.directories.add(layout.buildDirectory.dir("generated/notices/assets").get().asFile.absolutePath)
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
            // The emulator is x86_64; phones are arm64.
            ndk { abiFilters += setOf("arm64-v8a", "x86_64") }
        }
        release {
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

// CleanerTest runs the cleaning cases that the Python and Rust tests run too.
tasks.withType<Test>().configureEach {
    val cases = rootDir.resolve("../tests/data/report_cleaning.json")
    inputs.file(cases).withPropertyName("reportCases").withPathSensitivity(PathSensitivity.NONE)
    systemProperty("intermux.reportCases", cases.absolutePath)
}

// ExportedComponentsTest reads the finished manifests of both build types, libraries' entries included.
androidComponents {
    onVariants { variant ->
        val merged = variant.artifacts.get(com.android.build.api.artifact.SingleArtifact.MERGED_MANIFEST)
        tasks.withType<Test>().configureEach {
            inputs.file(merged).withPropertyName("mergedManifest-${variant.name}").withPathSensitivity(PathSensitivity.NONE)
            jvmArgumentProviders.add(CommandLineArgumentProvider {
                listOf("-Dintermux.manifest.${variant.name}=${merged.get().asFile.absolutePath}")
            })
        }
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

// Generate THIRD_PARTY_NOTICES.md from the resolved runtime classpath and Go engine into APK assets.
val generateThirdPartyNotices = tasks.register("generateThirdPartyNotices") {
    val outDir = layout.buildDirectory.dir("generated/notices").get().asFile
    val depsJson = File(outDir, "android-deps.json")
    val outMd = File(outDir, "assets/THIRD_PARTY_NOTICES.md")
    val repoRoot = rootDir.parentFile
    val script = File(repoRoot, "scripts/make-notices.py")
    val goMod = File(repoRoot, "windows/engine/go.mod")
    val goSum = File(repoRoot, "windows/engine/go.sum")
    val bydelLicense = File(repoRoot, "android/third_party/bydel-client/LICENSE")
    val fontGrotesk = File(repoRoot, "rust/intermux-ui/fonts/SchibstedGrotesk-OFL.txt")
    val fontMono = File(repoRoot, "rust/intermux-ui/fonts/JetBrainsMono-OFL.txt")
    inputs.file(script).withPathSensitivity(PathSensitivity.NONE)
    inputs.files(configurations.getByName("releaseRuntimeClasspath"))
    inputs.file(goMod).withPathSensitivity(PathSensitivity.NONE)
    inputs.file(goSum).withPathSensitivity(PathSensitivity.NONE)
    inputs.file(bydelLicense).withPathSensitivity(PathSensitivity.NONE)
    inputs.file(fontGrotesk).withPathSensitivity(PathSensitivity.NONE)
    inputs.file(fontMono).withPathSensitivity(PathSensitivity.NONE)
    inputs.property("gomodcache", System.getenv("GOMODCACHE").orEmpty())
    outputs.file(outMd)
    doLast {
        outMd.parentFile.mkdirs()
        val rt = configurations.getByName("releaseRuntimeClasspath")
        val xmlFactory = DocumentBuilderFactory.newInstance()
        val items = mutableListOf<String>()

        fun pomText(el: org.w3c.dom.Element?, tag: String): String {
            if (el == null) return ""
            val nodes = el.getElementsByTagName(tag)
            return if (nodes.length > 0) nodes.item(0).textContent?.trim().orEmpty() else ""
        }

        fun resolvePom(group: String, artifact: String, version: String): Pair<String, String> {
            val compId = org.gradle.internal.component.external.model.DefaultModuleComponentIdentifier.newId(
                org.gradle.api.internal.artifacts.DefaultModuleIdentifier.newId(group, artifact),
                version,
            )
            val result = dependencies.createArtifactResolutionQuery()
                .forComponents(compId)
                .withArtifacts(org.gradle.maven.MavenModule::class.java, org.gradle.maven.MavenPomArtifact::class.java)
                .execute()
            val pomFile = result.resolvedComponents.firstOrNull()
                ?.getArtifacts(org.gradle.maven.MavenPomArtifact::class.java)
                ?.filterIsInstance<org.gradle.api.artifacts.result.ResolvedArtifactResult>()
                ?.firstOrNull()
                ?.file
                ?: File(gradle.gradleUserHomeDir, "caches/modules-2/files-2.1/$group/$artifact/$version")
                    .walkTopDown().firstOrNull { it.isFile && it.extension == "pom" }
                ?: return "" to ""
            val doc = xmlFactory.newDocumentBuilder().parse(pomFile)
            val root = doc.documentElement
            var lic = ""
            val licNodes = root.getElementsByTagName("license")
            if (licNodes.length > 0) {
                val n = pomText(licNodes.item(0) as org.w3c.dom.Element, "name")
                if (n.contains("Apache", ignoreCase = true)) lic = "Apache-2.0"
                else if (n.isNotEmpty()) lic = n
            }
            var org = ""
            val orgNodes = root.getElementsByTagName("organization")
            if (orgNodes.length > 0) {
                org = pomText(orgNodes.item(0) as org.w3c.dom.Element, "name")
            }
            if (org.isEmpty()) {
                val devNodes = root.getElementsByTagName("developer")
                if (devNodes.length > 0) {
                    val d = devNodes.item(0) as org.w3c.dom.Element
                    org = pomText(d, "name").ifEmpty { pomText(d, "organization") }
                }
            }
            if (lic.isEmpty()) {
                val parents = root.getElementsByTagName("parent")
                if (parents.length > 0) {
                    val p = parents.item(0) as org.w3c.dom.Element
                    val (pl, po) = resolvePom(pomText(p, "groupId"), pomText(p, "artifactId"), pomText(p, "version"))
                    if (pl.isNotEmpty()) lic = pl
                    if (org.isEmpty()) org = po
                }
            }
            return lic to org
        }

        fun jsonEsc(s: String): String =
            "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "\\n").replace("\r", "") + "\""

        val seen = mutableSetOf<String>()
        val resolved = rt.resolvedConfiguration.resolvedArtifacts.sortedBy { "${it.moduleVersion.id.group}:${it.moduleVersion.id.name}" }
        for (art in resolved) {
            val id = art.moduleVersion.id
            if (id.group == "unspecified" || art.file.name == "engine.aar") continue
            val coord = "${id.group}:${id.name}:${id.version}"
            if (!seen.add(coord)) continue
            val (licRaw, crRaw) = resolvePom(id.group, id.name, id.version)
            val cr = crRaw.ifEmpty {
                when {
                    id.group.startsWith("androidx.") -> "The Android Open Source Project"
                    id.group.startsWith("com.google.") -> "Google LLC"
                    id.group.startsWith("org.jetbrains") -> "JetBrains s.r.o."
                    id.group == "org.jspecify" -> "The JSpecify Authors"
                    else -> ""
                }
            }
            var licSrc = ""
            if (art.file.isFile && (art.file.name.endsWith(".jar") || art.file.name.endsWith(".aar"))) {
                ZipFile(art.file).use { zf ->
                    val entries = zf.entries()
                    while (entries.hasMoreElements()) {
                        val e = entries.nextElement()
                        val nl = e.name.lowercase()
                        if (!e.isDirectory && (nl.contains("license") || nl.contains("notice") || nl.contains("copying"))) {
                            licSrc = "${art.file.absolutePath}!${e.name}"
                            break
                        }
                    }
                }
            }
            items.add(
                "{" +
                    "\"name\":${jsonEsc("${id.group}:${id.name}")}," +
                    "\"version\":${jsonEsc(id.version)}," +
                    "\"licence\":${jsonEsc(licRaw)}," +
                    "\"copyright\":${jsonEsc(cr)}," +
                    "\"licence_source\":${jsonEsc(licSrc)}," +
                    "\"artifact\":${jsonEsc(art.file.absolutePath)}" +
                    "}",
            )
        }
        depsJson.writeText("[\n" + items.joinToString(",\n") + "\n]\n")

        val cmd = mutableListOf(
            "python3", script.absolutePath,
            "--platform", "android",
            "--repo", repoRoot.absolutePath,
            "--android-deps-json", depsJson.absolutePath,
            "--go-dir", File(repoRoot, "windows/engine").absolutePath,
            "--out", outMd.absolutePath,
        )
        System.getenv("GOMODCACHE")?.takeIf { it.isNotBlank() }?.let {
            cmd.addAll(listOf("--go-gomodcache", it))
        }
        val proc = ProcessBuilder(cmd).redirectErrorStream(true).start()
        val output = proc.inputStream.bufferedReader().readText()
        val rc = proc.waitFor()
        if (rc != 0) {
            throw GradleException("make-notices.py failed (exit $rc):\n$output")
        }
    }
}

tasks.named("preBuild").configure {
    dependsOn(generateThirdPartyNotices)
}
