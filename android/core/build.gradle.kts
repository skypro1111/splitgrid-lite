plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "dev.splitgrid.remote.core"
    compileSdk = 35

    defaultConfig {
        minSdk = 26
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }
}

// Work around UniFFI 0.29 Kotlin codegen where a sealed-class variant shares a name with a
// top-level record used in its own constructor (e.g. CmdBody.Answer -> List<Answer>).
val fixUniffiShadowedTypes = tasks.register("fixUniffiShadowedTypes") {
    val bindingFile = file("src/main/java/uniffi/sg_remote_core/sg_remote_core.kt")
    inputs.file(bindingFile)
    outputs.file(bindingFile)
    doLast {
        if (!bindingFile.exists()) return@doLast
        var src = bindingFile.readText()
        val replacements = listOf(
            "val `answers`: List<Answer>) : CmdBody()" to "val `answers`: List<uniffi.sg_remote_core.Answer>) : CmdBody()",
            "val `hello`: Hello) : FwdMsg()" to "val `hello`: uniffi.sg_remote_core.Hello) : FwdMsg()",
            "val `session`: Session) : FwdMsg()" to "val `session`: uniffi.sg_remote_core.Session) : FwdMsg()",
            "val `questions`: List<Question>) : Pending()" to "val `questions`: List<uniffi.sg_remote_core.Question>) : Pending()",
            "val `frame`: BrowserFrame) : ToViewer()" to "val `frame`: uniffi.sg_remote_core.BrowserFrame) : ToViewer()",
            "val `action`: BrowserAction) : ViewerMsg()" to "val `action`: uniffi.sg_remote_core.BrowserAction) : ViewerMsg()",
        )
        var changed = false
        for ((from, to) in replacements) {
            if (src.contains(from)) {
                src = src.replace(from, to)
                changed = true
            }
        }
        if (changed) {
            bindingFile.writeText(src)
        }
    }
}

tasks.matching { it.name.startsWith("compile") && it.name.endsWith("Kotlin") }.configureEach {
    dependsOn(fixUniffiShadowedTypes)
}

dependencies {
    api("net.java.dev.jna:jna:5.15.0@aar")
    api("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.9.0")
    compileOnly("androidx.annotation:annotation:1.9.1")
}
