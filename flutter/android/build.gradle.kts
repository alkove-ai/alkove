group = "ai.alkove.alkove_flutter"
version = "0.1.0"

buildscript {
    val kotlinVersion = "2.4.20"
    repositories {
        google()
        mavenCentral()
    }

    dependencies {
        classpath("com.android.tools.build:gradle:9.3.1")
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:$kotlinVersion")
    }
}

// ai.alkove:alkove comes from maven.alkove.ai, for the app's modules too
rootProject.allprojects {
    repositories {
        google()
        mavenCentral()
        maven("https://maven.alkove.ai")
    }
}

plugins {
    id("com.android.library")
}

android {
    namespace = "ai.alkove.alkove_flutter"

    compileSdk = 36

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            java.srcDirs("src/main/kotlin")
        }
    }

    defaultConfig {
        minSdk = 24
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

dependencies {
    implementation("ai.alkove:alkove:0.6.0")
}
