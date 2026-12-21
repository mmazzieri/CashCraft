import java.net.URI
import java.net.URISyntaxException
import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The library the app shares with the desktop, built by cargo-ndk from crates/ffi.
val rustLibs = layout.buildDirectory.dir("rust/jniLibs")
val repository = rootDir.resolve("../..")

val buildRust by tasks.registering(Exec::class) {
    description = "Builds cashcraft-ffi for the phone's processors."
    workingDir = repository
    val out = rustLibs.get().asFile.absolutePath
    commandLine(
        "cargo", "ndk", "--platform", "26", "-t", "arm64-v8a", "-t", "x86_64", "-o", out,
        "build", "--release", "-p", "cashcraft-ffi",
    )
    inputs.dir(repository.resolve("crates/ffi"))
    for (c in listOf("engine")) inputs.dir(repository.resolve("crates/$c"))
    inputs.file(repository.resolve("Cargo.lock"))
    inputs.file(repository.resolve("Cargo.toml"))
    outputs.dir(out)
}

// The brand the app is built under: its name, identifier, icons and default service (docs/mobile.md,
// "Another brand"). CashCraft's own unless `-Pbrand=<file>` or CASHCRAFT_BRAND names another file.
class Brand(val appName: String, val applicationId: String, val serviceUrl: String, val icons: File)

fun readBrand(): Brand {
    val chosen = (findProperty("brand") as String?) ?: System.getenv("CASHCRAFT_BRAND")
    val file = if (chosen.isNullOrBlank()) rootDir.resolve("brand/cashcraft/brand.properties")
               else rootDir.resolve(chosen)
    fun wrong(why: String): Nothing = throw GradleException("Brand file $file: $why")
    if (!file.isFile) wrong("there is no such file")
    val p = Properties()
    file.reader(Charsets.UTF_8).use { p.load(it) }
    val known = setOf("appName", "applicationId", "serviceUrl", "icons")
    val unknown = p.stringPropertyNames() - known
    if (unknown.isNotEmpty()) wrong("unknown keys ${unknown.sorted()}; the keys are ${known.sorted()}")
    fun need(key: String): String = p.getProperty(key)?.trim()?.takeIf { it.isNotEmpty() }
        ?: wrong("$key is missing")
    val appName = need("appName")
    if (appName.length > 50 || appName.any { it.isISOControl() }) wrong("appName must be one short line")
    val applicationId = need("applicationId")
    if (!Regex("[a-zA-Z][a-zA-Z0-9_]*(\\.[a-zA-Z][a-zA-Z0-9_]*)+").matches(applicationId)) {
        wrong("applicationId '$applicationId' is not an Android application id, like org.example.app")
    }
    val serviceUrl = p.getProperty("serviceUrl")?.trim().orEmpty()
    if (serviceUrl.isNotEmpty()) {
        val uri = try { URI(serviceUrl) } catch (e: URISyntaxException) { null }
        if (uri == null || uri.scheme != "https" || uri.host.isNullOrEmpty() || uri.rawUserInfo != null) {
            wrong("serviceUrl must be empty or an https:// address with a host")
        }
    }
    val source = file.parentFile.resolve(need("icons"))
    // Only the five launcher icons are taken from the brand, so its folder cannot bring in other resources.
    val icons = layout.buildDirectory.dir("brand/res").get().asFile
    icons.deleteRecursively()
    for (density in listOf("mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi")) {
        val icon = source.resolve("mipmap-$density/ic_launcher.png")
        if (!icon.isFile) wrong("icons: $source has no mipmap-$density/ic_launcher.png")
        icon.copyTo(icons.resolve("mipmap-$density/ic_launcher.png"))
    }
    return Brand(appName, applicationId, serviceUrl, icons)
}

val brand = readBrand()

/** The name as an Android string resource, in quotes so its spaces are kept as written. */
fun resourceText(s: String): String {
    val escaped = s.replace("\\", "\\\\").replace("'", "\\'").replace("\"", "\\\"")
    val literal = if (escaped.startsWith("@") || escaped.startsWith("?")) "\\$escaped" else escaped
    return "\"$literal\""
}

/** A Java string literal for BuildConfig. */
fun javaString(s: String): String = "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"") + "\""

android {
    namespace = "it.mauromazzieri.cashcraft"
    compileSdk = 35

    defaultConfig {
        applicationId = brand.applicationId
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        resValue("string", "app_name", resourceText(brand.appName))
        // The synchronisation service the app uses by default; empty when there is none.
        buildConfigField("String", "SERVICE_URL", javaString(brand.serviceUrl))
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

    buildFeatures {
        compose = true
        buildConfig = true
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDir(rustLibs)
            res.srcDir(brand.icons)
        }
    }
}

kotlin {
    compilerOptions { jvmTarget.set(JvmTarget.JVM_17) }
}

tasks.named("preBuild") { dependsOn(buildRust) }

dependencies {
    val compose = platform("androidx.compose:compose-bom:2025.05.01")
    implementation(compose)
    implementation("androidx.core:core-ktx:1.16.0")
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.9.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")
}
