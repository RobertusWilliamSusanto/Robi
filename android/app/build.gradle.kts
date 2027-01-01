plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val releaseKeystorePath = System.getenv("ROBI_KEYSTORE_PATH")?.takeIf { it.isNotBlank() }
val releaseKeystorePass = System.getenv("ROBI_KEYSTORE_PASS")?.takeIf { it.isNotBlank() }
val releaseKeyAlias = System.getenv("ROBI_KEY_ALIAS")?.takeIf { it.isNotBlank() }
val releaseKeyPass = System.getenv("ROBI_KEY_PASS")?.takeIf { it.isNotBlank() }
val hasReleaseSigning = releaseKeystorePath != null &&
    releaseKeystorePass != null &&
    releaseKeyAlias != null &&
    releaseKeyPass != null

android {
    namespace = "dev.robi.link"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.robi.link"
        minSdk = 29
        targetSdk = 35
        versionCode = 2
        versionName = "0.5.0"
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = releaseKeystorePass
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPass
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
            signingConfig = if (hasReleaseSigning) {
                signingConfigs.getByName("release")
            } else {
                // Fallback to debug signing only when ROBI_KEYSTORE_* env vars are absent.
                signingConfigs.getByName("debug")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    packaging {
        resources {
            excludes += listOf(
                "META-INF/*.kotlin_module",
                "META-INF/LICENSE*",
                "META-INF/NOTICE*",
                "DebugProbesKt.bin",
            )
        }
    }
}

dependencies {
    implementation("com.google.zxing:core:3.5.3")
    testImplementation("junit:junit:4.13.2")
}
