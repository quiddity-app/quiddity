import org.gradle.testing.jacoco.plugins.JacocoTaskExtension
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "uk.co.aylett.quiddity.sync"
    compileSdk = 37

    defaultConfig {
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        // 17, not 8: the JDK that builds this (21) warns about 8, and D8
        // desugars 17's language features down to minSdk.
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildTypes {
        getByName("debug") {
            // `createDebugUnitTestCoverageReport` writes the JaCoCo report
            // that CI hands to SonarCloud.
            enableUnitTestCoverage = true
        }
    }

    testCoverage {
        // The default is older than the JDK the tests run on.
        jacocoVersion = "0.8.12"
    }

    testOptions {
        unitTests {
            // Robolectric reads the manifest and resources from the build.
            isIncludeAndroidResources = true
            all { test ->
                // JaCoCo and Robolectric each rewrite classes: this is what
                // lets them share a JVM.
                (test.extensions.findByName("jacoco") as? JacocoTaskExtension)?.apply {
                    isIncludeNoLocationClasses = true
                    excludes = listOf("jdk.internal.*")
                }
            }
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_17
    }
}

// The versions this resolves must not move under a build, and a resolution
// that can't be repeated fails it. There is no lock file: Renovate doesn't
// keep one current, and the generated project around this module isn't ours to
// lock. A conflict fails on the configurations that only declare or only
// publish what the module needs; the ones that resolve a classpath keep Gradle's
// highest-wins, as AGP, Kotlin and the test libraries disagree about a good many
// transitive versions that aren't ours to settle.
configurations.configureEach {
    resolutionStrategy {
        if (isCanBeConsumed && !isCanBeResolved && !isCanBeDeclared) {
            failOnVersionConflict()
        }
        if (!isCanBeConsumed && !isCanBeResolved && isCanBeDeclared) {
            failOnVersionConflict()
        }
        failOnNonReproducibleResolution()
    }
}

// The Android jars Robolectric loads, fetched through Gradle: see the script.
apply(from = "../../robolectric.gradle.kts")

dependencies {
    implementation("androidx.core:core-ktx:1.19.1")
    // The type of the activity Tauri hands a plugin's lifecycle callbacks. Its
    // own module keeps it to itself, so it is declared here for what we override.
    implementation("androidx.appcompat:appcompat:1.8.0")
    implementation("androidx.work:work-runtime:2.12.0")
    implementation(project(":tauri-android"))

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation("androidx.test:core:1.7.0")
    testImplementation("androidx.work:work-testing:2.12.0")
}
