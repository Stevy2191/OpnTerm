// SPDX-License-Identifier: GPL-3.0-or-later
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The app shares OpnTerm's version: the workspace version in the root Cargo.toml.
val repoRoot: File = rootDir.parentFile.parentFile
val opntermVersion: String = Regex("""(?m)^version\s*=\s*"([^"]+)"""")
    .find(repoRoot.resolve("Cargo.toml").readText())!!.groupValues[1]

/** 0.2.3 -> 2003: always increasing for releases, as Android requires. */
fun versionCodeOf(v: String): Int {
    val (major, minor, patch) = v.substringBefore('-').split('.').map { it.toInt() }
    return major * 1_000_000 + minor * 1_000 + patch
}

// Release signing from the environment (CI secrets) or keystore.properties
// (local builds). Without either, release builds are left unsigned.
val signing = Properties().apply {
    val f = rootProject.file("keystore.properties")
    if (f.exists()) f.inputStream().use { load(it) }
}
fun signingValue(key: String, env: String): String? =
    System.getenv(env)?.takeIf { it.isNotEmpty() } ?: signing.getProperty(key)

fun uniffiKotlin(profile: String) = layout.buildDirectory.dir("generated/uniffi/$profile")
fun rustJniLibs(profile: String) = layout.buildDirectory.dir("rust/$profile/jniLibs")

android {
    namespace = "io.github.stevy2191.opnterm"
    compileSdk = 35

    defaultConfig {
        applicationId = "io.github.stevy2191.opnterm"
        minSdk = 28
        targetSdk = 35
        versionName = opntermVersion
        versionCode = versionCodeOf(opntermVersion)
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // Screenshots from the end-to-end test land in
        // build/outputs/connected_android_test_additional_output.
        testInstrumentationRunnerArguments["useTestStorageService"] = "true"
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    signingConfigs {
        create("release") {
            val store = signingValue("storeFile", "ANDROID_KEYSTORE_FILE")
            if (store != null) {
                storeFile = file(store)
                storePassword = signingValue("storePassword", "ANDROID_KEYSTORE_PASSWORD")
                keyAlias = signingValue("keyAlias", "ANDROID_KEY_ALIAS")
                keyPassword = signingValue("keyPassword", "ANDROID_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            val release = signingConfigs.getByName("release")
            if (release.storeFile != null) signingConfig = release
        }
        debug {
            applicationIdSuffix = ".debug"
        }
    }

    sourceSets["debug"].jniLibs.srcDir(rustJniLibs("debug"))
    sourceSets["release"].jniLibs.srcDir(rustJniLibs("release"))
    sourceSets["debug"].java.srcDir(uniffiKotlin("debug"))
    sourceSets["release"].java.srcDir(uniffiKotlin("release"))

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    packaging {
        jniLibs { useLegacyPackaging = false }
    }
    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

// Builds the Rust core (libopnterm_mobile.so for each ABI) and its Kotlin
// bindings with crates/opnterm-mobile/build-android.sh: a Rust debug build
// for the debug app, an optimised one for the release app.
fun registerRustBuild(profile: String) = tasks.register<Exec>("buildRust${profile.replaceFirstChar { it.uppercase() }}") {
    inputs.dir(repoRoot.resolve("crates"))
    inputs.file(repoRoot.resolve("Cargo.lock"))
    outputs.dir(rustJniLibs(profile))
    outputs.dir(uniffiKotlin(profile))
    workingDir = repoRoot
    commandLine(
        "bash", "crates/opnterm-mobile/build-android.sh",
        rustJniLibs(profile).get().asFile.absolutePath,
        uniffiKotlin(profile).get().asFile.absolutePath,
        profile,
    )
}
val buildRustDebug = registerRustBuild("debug")
val buildRustRelease = registerRustBuild("release")
tasks.configureEach {
    when {
        name.startsWith("merge") && name.contains("Debug") && name.endsWith("JniLibFolders") -> dependsOn(buildRustDebug)
        name.startsWith("merge") && name.contains("Release") && name.endsWith("JniLibFolders") -> dependsOn(buildRustRelease)
        name == "compileDebugKotlin" || name == "compileDebugUnitTestKotlin" -> dependsOn(buildRustDebug)
        name == "compileReleaseKotlin" || name == "compileReleaseUnitTestKotlin" -> dependsOn(buildRustRelease)
        name == "compileDebugAndroidTestKotlin" -> dependsOn(buildRustDebug)
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2025.07.00")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.compose.ui:ui-tooling-preview")
    debugImplementation("androidx.compose.ui:ui-tooling")
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.core:core-ktx:1.16.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.9.2")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.2")
    implementation("androidx.lifecycle:lifecycle-process:2.9.2")
    implementation("androidx.biometric:biometric:1.1.0")
    // biometric pulls in fragment 1.2, whose FragmentActivity refuses the
    // request codes of the Activity Result API ("Can only use lower 16 bits
    // for requestCode"): every launcher (QR scan, file pickers) crashed.
    implementation("androidx.fragment:fragment-ktx:1.8.6")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
    // UniFFI's Kotlin bindings call the Rust library through JNA.
    implementation("net.java.dev.jna:jna:5.17.0@aar")
    // Scans a WireGuard .conf from the router's QR code. Apache-2.0, no Play services.
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    // Passkey sign-in to a server (Android 14+: the system's passkey providers, no Play services).
    implementation("androidx.credentials:credentials:1.5.0")
    // Notifications pushed through the ntfy app (#111). Apache-2.0, no Play services.
    implementation("org.unifiedpush.android:connector:3.1.2")

    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test:rules:1.6.1")
    androidTestImplementation("androidx.test.services:storage:1.5.0")
    androidTestUtil("androidx.test.services:test-services:1.5.0")
    androidTestImplementation(composeBom)
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
