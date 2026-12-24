import groovy.json.JsonOutput
import groovy.json.JsonSlurper
import java.net.URI
import java.util.zip.ZipInputStream

plugins {
    id("com.android.application")
}

/** release.json at the repo root: the version, wire protocol and rollback number all parts share. */
val releaseInfo = JsonSlurper().parseText(
    providers.fileContents(rootProject.layout.projectDirectory.file("../release.json")).asText.get(),
) as Map<*, *>

android {
    namespace = "rppg.checkin"
    compileSdk = 37

    defaultConfig {
        applicationId = "rppg.checkin"
        minSdk = 29
        targetSdk = 36
        // Must rise with each release: Android refuses to install a lower one over a higher one.
        versionCode = 2
        versionName = releaseInfo["version"] as String
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    androidResources {
        noCompress += listOf("task", "tflite")
    }
    packaging {
        resources.excludes += "META-INF/*"
        jniLibs {
            // The QNN delegate loads the Hexagon skel libraries from nativeLibraryDir, so the
            // libraries must be extracted at install time rather than mapped from the APK.
            useLegacyPackaging = true
            // Only the DSP generations that exist on Snapdragon 8 Gen 1 and newer are kept
            // (V69 is 8 Gen 1, V73 8 Gen 2 = S23, V75 8 Gen 3, V79 8 Elite).
            excludes += listOf("**/libQnnDsp*.so", "**/libQnnHtpV68*.so", "**/libQnnHtpV81*.so", "**/libQnnHtpV85*.so")
        }
    }
}

/**
 * Puts the files the app shares with the rest of the project into its assets: docs/regions.json
 * (the region point list, one copy for phone, hub and Python) and MediaPipe's face model, which
 * is downloaded once into models-cache/ (kept out of git).
 */
abstract class SharedAssets : DefaultTask() {
    @get:InputFile
    abstract val regions: RegularFileProperty

    @get:Internal
    abstract val modelCache: RegularFileProperty

    @get:Input
    abstract val modelUrl: Property<String>

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @TaskAction
    fun run() {
        val out = outputDir.get().asFile
        out.mkdirs()
        regions.get().asFile.copyTo(File(out, "regions.json"), overwrite = true)
        val model = modelCache.get().asFile
        if (!model.exists()) {
            model.parentFile.mkdirs()
            logger.lifecycle("Downloading ${modelUrl.get()}")
            URI(modelUrl.get()).toURL().openStream().use { input -> model.outputStream().use { input.copyTo(it) } }
        }
        model.copyTo(File(out, "face_landmarker.task"), overwrite = true)
    }
}

val sharedAssets = tasks.register<SharedAssets>("sharedAssets") {
    regions.set(rootProject.file("../docs/regions.json"))
    modelCache.set(project.file("models-cache/face_landmarker.task"))
    modelUrl.set(
        "https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/latest/face_landmarker.task",
    )
}

/**
 * Qualcomm AI Hub's MediaPipe face detector and landmark models (TFLite, Apache-2.0, from the
 * Hugging Face model card qualcomm/MediaPipe-Face-Detection, release v0.69.0), float and w8a8.
 * Downloaded once into models-cache/ (kept out of git) and packed as assets qnn/<precision>/.
 */
abstract class QnnModels : DefaultTask() {
    @get:Input
    abstract val zips: MapProperty<String, String>

    @get:Internal
    abstract val cacheDir: DirectoryProperty

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @TaskAction
    fun run() {
        for ((precision, url) in zips.get()) {
            val cached = File(cacheDir.get().asFile, "qnn-$precision")
            if (!File(cached, "face_landmark_detector.tflite").exists()) {
                cached.mkdirs()
                logger.lifecycle("Downloading $url")
                ZipInputStream(URI(url).toURL().openStream()).use { zip ->
                    while (true) {
                        val entry = zip.nextEntry ?: break
                        if (entry.isDirectory) continue
                        File(cached, File(entry.name).name).outputStream().use { zip.copyTo(it) }
                    }
                }
            }
            val out = File(outputDir.get().asFile, "qnn/$precision").apply { mkdirs() }
            for (name in listOf("face_detector.tflite", "face_landmark_detector.tflite")) {
                File(cached, name).copyTo(File(out, name), overwrite = true)
            }
        }
    }
}

val qnnModels = tasks.register<QnnModels>("qnnModels") {
    val base = "https://qaihub-public-assets.s3.us-west-2.amazonaws.com/qai-hub-models/models/mediapipe_face/releases/v0.69.0"
    zips.put("float", "$base/mediapipe_face-tflite-float.zip")
    zips.put("w8a8", "$base/mediapipe_face-tflite-w8a8.zip")
    cacheDir.set(project.file("models-cache"))
}

/**
 * The signed build card (docs/PROTOCOL.md section 16) as the asset build-card.json. It is made by
 * `node tools/stamp.mjs` before a build. Without a card for the commit being built, an unsigned
 * card is embedded and a warning printed; the build never fails over it.
 */
abstract class BuildCard : DefaultTask() {
    @get:InputFiles
    abstract val card: ConfigurableFileCollection

    /** Empty when git is not there. */
    @get:Input
    abstract val head: Property<String>

    @get:Input
    abstract val dirty: Property<Boolean>

    @get:Input
    abstract val version: Property<String>

    @get:Input
    abstract val proto: Property<Int>

    @get:Input
    abstract val release: Property<Int>

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @TaskAction
    fun run() {
        val out = File(outputDir.get().asFile.apply { mkdirs() }, "build-card.json")
        val file = card.singleFile
        val commit = head.get()
        var why = "there is no ${file.name}"
        if (file.isFile) {
            val signed = runCatching {
                val json = JsonSlurper().parseText(file.readText()) as Map<*, *>
                val text = json["card"] as String
                Triple(text, json["sig"] as String, JsonSlurper().parseText(text) as Map<*, *>)
            }.getOrNull()
            if (signed == null) {
                why = "${file.name} cannot be read"
            } else if (commit.isNotEmpty() && signed.third["commit"] != commit) {
                why = "${file.name} is for another commit"
            } else if (commit.isNotEmpty() && signed.third["dirty"] != dirty.get()) {
                why = "files changed since ${file.name} was made"
            } else {
                out.writeText(JsonOutput.toJson(mapOf("card" to signed.first, "sig" to signed.second)))
                return
            }
        }
        logger.warn("WARNING: unsigned build card, $why (run node tools/stamp.mjs before the build)")
        val text = JsonOutput.toJson(
            linkedMapOf(
                "v" to 1, "role" to "phone", "arch" to "any", "version" to version.get(),
                "commit" to commit.ifEmpty { "unknown" }, "dirty" to dirty.get(),
                "built_ms" to System.currentTimeMillis(), "proto" to proto.get(), "release" to release.get(),
            ),
        )
        out.writeText(JsonOutput.toJson(mapOf("card" to text, "sig" to "")))
    }
}

/** The output of a git command in the repo, or an empty string when git or the repo is missing. */
fun git(vararg args: String): Provider<String> {
    val repo = rootProject.file("..")
    return providers.provider {
        runCatching {
            val run = providers.exec {
                commandLine("git", "-C", repo.absolutePath, *args)
                isIgnoreExitValue = true
            }
            if (run.result.get().exitValue == 0) run.standardOutput.asText.get().trim() else ""
        }.getOrDefault("")
    }
}

val buildCard = tasks.register<BuildCard>("buildCard") {
    card.from(rootProject.file("../build-card/phone-any.json"))
    head.set(git("rev-parse", "HEAD"))
    dirty.set(git("status", "--porcelain", "--", "phone", "release.json", "docs/regions.json").map { it.isNotEmpty() })
    version.set(releaseInfo["version"] as String)
    proto.set((releaseInfo["proto"] as Number).toInt())
    release.set((releaseInfo["release"] as Number).toInt())
    // Always run: the warning about an unsigned card must show on every build.
    outputs.upToDateWhen { false }
}

androidComponents {
    onVariants { variant ->
        variant.sources.assets?.addGeneratedSourceDirectory(sharedAssets, SharedAssets::outputDir)
        variant.sources.assets?.addGeneratedSourceDirectory(qnnModels, QnnModels::outputDir)
        variant.sources.assets?.addGeneratedSourceDirectory(buildCard, BuildCard::outputDir)
    }
}

tasks.withType<Test>().configureEach {
    systemProperty("rppg.repo", rootProject.file("..").absolutePath)
}

dependencies {
    val camerax = "1.7.0"
    implementation("androidx.camera:camera-core:$camerax")
    implementation("androidx.camera:camera-camera2:$camerax")
    implementation("androidx.camera:camera-lifecycle:$camerax")
    implementation("androidx.camera:camera-view:$camerax")
    implementation("androidx.activity:activity-ktx:1.13.0")
    implementation("com.google.mediapipe:tasks-vision:1.4.0")
    implementation("com.squareup.okhttp3:okhttp:5.5.1")

    // NPU test (docs/SETUP.md "NPU test"). LiteRT 1.4.2 is the interpreter the Qualcomm models
    // were exported for. The two com.qualcomm.qti libraries (QNN delegate and QNN runtime with
    // the Hexagon HTP libraries, QAIRT 2.53.0) are under the "Qualcomm AI Hub Model License"
    // (https://softwarecenter.qualcomm.com/api/download/software/licenses/ai_model_hub/v1/LICENSE.pdf),
    // which the project owner has accepted for these two libraries only. Keep both on one version.
    val litert = "1.4.2"
    implementation("com.google.ai.edge.litert:litert:$litert")
    implementation("com.google.ai.edge.litert:litert-gpu:$litert")
    implementation("com.qualcomm.qti:qnn-litert-delegate:2.53.0")
    implementation("com.qualcomm.qti:qnn-runtime:2.53.0")
    implementation("org.eclipse.paho:org.eclipse.paho.client.mqttv3:1.2.5")
    // QR decoding for pairing (docs/PROTOCOL.md section 15): the core decoder only, Apache-2.0.
    implementation("com.google.zxing:core:3.5.3")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20261213")
}
