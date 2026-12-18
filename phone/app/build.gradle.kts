import java.net.URI

plugins {
    id("com.android.application")
}

android {
    namespace = "rppg.checkin"
    compileSdk = 37

    defaultConfig {
        applicationId = "rppg.checkin"
        minSdk = 29
        targetSdk = 36
        versionCode = 1
        versionName = "0.1"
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
        noCompress += "task"
    }
    packaging {
        resources.excludes += "META-INF/*"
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

androidComponents {
    onVariants { variant ->
        variant.sources.assets?.addGeneratedSourceDirectory(sharedAssets, SharedAssets::outputDir)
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
    implementation("org.eclipse.paho:org.eclipse.paho.client.mqttv3:1.2.5")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20261213")
}
