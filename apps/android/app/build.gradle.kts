plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val generated = layout.buildDirectory.dir("generated/wunoo")

android {
    namespace = "app.wunoo"
    compileSdk = 36
    defaultConfig {
        applicationId = "app.wunoo"
        // Android 11: the first version that lets apps write to Downloads directly.
        minSdk = 30
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        // JNA brings more, but the core is only built for these.
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }
    // Made by scripts/android-key.sh, and in nobody's hands but those of whoever releases Wunoo.
    System.getenv("WUNOO_ANDROID_KEY_FILE").takeUnless { it.isNullOrEmpty() }?.let { key ->
        signingConfigs.create("lasting") {
            storeFile = file(key)
            storePassword = System.getenv("WUNOO_ANDROID_KEY_PASSWORD")
            keyAlias = "wunoo"
            keyPassword = storePassword
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Without the lasting one it can be tried out, but no other version can be put over it.
            signingConfig = signingConfigs.getByName(if (System.getenv("WUNOO_ANDROID_KEY_FILE").isNullOrEmpty()) "debug" else "lasting")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures { compose = true; buildConfig = true }
    sourceSets["main"].apply {
        java.srcDir(generated.map { it.dir("kotlin") })
        jniLibs.srcDir(generated.map { it.dir("jniLibs") })
    }
    packaging { resources.excludes += "/META-INF/{AL2.0,LGPL2.1}" }
    lint { checkReleaseBuilds = false }
}

kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

/**
 * The shared Rust core and its bindings. `-Pabi=x86_64` builds just one ABI, and `-Pcore=release` a
 * fast one for a debug build too.
 */
val buildCore by tasks.registering(Exec::class) {
    val root = rootDir.resolve("../..")
    val release = findProperty("core") == "release" || gradle.startParameter.taskNames.any { it.contains("Release") }
    val abis = (findProperty("abi") as String?)?.split(",") ?: listOf("arm64-v8a", "x86_64")
    workingDir = root
    commandLine(listOf("scripts/build-android-core.sh", if (release) "release" else "debug") + abis)
    inputs.dir(root.resolve("crates/wunoo-core/src"))
    inputs.dir(root.resolve("lang"))
    inputs.files(root.resolve("crates/wunoo-core/Cargo.toml"), root.resolve("Cargo.lock"), root.resolve("scripts/build-android-core.sh"))
    inputs.property("args", listOf(release.toString()) + abis)
    outputs.dir(generated)
}
tasks.named("preBuild") { dependsOn(buildCore) }

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.12.01"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.activity:activity-compose:1.12.2")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.10.0")
    implementation("androidx.core:core-ktx:1.17.0")
    // Scans without Google Play services, which not every phone has.
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    implementation("net.java.dev.jna:jna:5.18.1@aar")
}
