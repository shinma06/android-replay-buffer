import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import java.util.zip.ZipFile
import org.jetbrains.intellij.platform.gradle.IntelliJPlatformType
import org.jetbrains.intellij.platform.gradle.tasks.VerifyPluginTask.FailureLevel
import org.jetbrains.kotlin.gradle.dsl.JvmDefaultMode
import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import org.jetbrains.kotlin.gradle.dsl.KotlinVersion
import org.jetbrains.kotlin.gradle.tasks.KotlinJvmCompile

plugins {
    kotlin("jvm") version "2.4.21"
    kotlin("plugin.compose") version "2.4.21"
    id("org.jetbrains.intellij.platform") version "2.19.0"
}

group = "io.github.shinma06.arb"
val devBaseVersion = providers.gradleProperty("devBaseVersion").orElse("1.3.0").get()
version = providers.gradleProperty("pluginVersion").orNull ?: "$devBaseVersion-SNAPSHOT"

repositories {
    mavenCentral()
    google()
    intellijPlatform {
        defaultRepositories()
    }
}

dependencies {
    implementation(project(":client-core"))

    intellijPlatform {
        if (providers.gradleProperty("useLocalPlatform").orNull == "true") {
            local(providers.gradleProperty("platformPath"))
        } else {
            androidStudio("2026.2.2.8")
        }
        bundledPlugin("org.jetbrains.android")
        bundledPlugin("com.intellij.java")
        // Compose/Jewel bundled with the IDE (intellij.platform.compose and intellij.platform.jewel.*).
        @Suppress("UnstableApiUsage")
        composeUI()
        // IntelliJ Plugin Verifier CLI (`verifyPlugin`).
        pluginVerifier()
    }

    testImplementation(kotlin("test-junit5"))
    testImplementation("org.junit.jupiter:junit-jupiter:5.13.4")
    // Layer-4 PDD architecture rules (Apache-2.0); test classpath only, never in the plugin ZIP.
    testImplementation("com.lemonappdev:konsist:0.17.3")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher:1.13.4")
}

java {
    sourceCompatibility = JavaVersion.VERSION_25
    targetCompatibility = JavaVersion.VERSION_25
}

tasks.withType<JavaCompile>().configureEach {
    options.release.set(25)
}

tasks.withType<KotlinJvmCompile>().configureEach {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_25)
        languageVersion.set(KotlinVersion.KOTLIN_2_4)
        apiVersion.set(KotlinVersion.KOTLIN_2_4)
        // Do not synthesise bridge overrides for @Deprecated / @Experimental default methods of platform
        // Kotlin interfaces (ToolWindowFactory.isApplicable / getAnchor / getIcon ...): the plugin only
        // implements what it declares, so Plugin Verifier reports nothing the code does not really use.
        jvmDefault.set(JvmDefaultMode.NO_COMPATIBILITY)
    }
}

intellijPlatform {
    pluginConfiguration {
        name = "Android Replay Buffer"
        version = project.version.toString()
        ideaVersion {
            sinceBuild = "262.9437.185"
            untilBuild = "262.*"
        }
    }

    pluginVerification {
        // G-M2: verify the exact IDE the plugin targets (Android Studio Rabbit 2026.2.2.8 = AI-262.*).
        ides {
            create(IntelliJPlatformType.AndroidStudio, "2026.2.2.8")
        }
        // Compatibility problems (missing class/method/field/extension point), internal /
        // override-only / non-extendable API usage, broken plugin descriptors, missing dependencies
        // and plugin structure warnings all fail the build. Only deprecated / experimental API usage
        // is reported without failing: the one remaining use is the experimental
        // `VirtualFilePreCloseCheck` extension point (unsaved-trim guard in ArbBundlePreCloseCheck),
        // which has no stable replacement. Re-evaluate it on every Android Studio bump.
        failureLevel = listOf(
            FailureLevel.COMPATIBILITY_PROBLEMS,
            FailureLevel.INTERNAL_API_USAGES,
            FailureLevel.OVERRIDE_ONLY_API_USAGES,
            FailureLevel.NON_EXTENDABLE_API_USAGES,
            FailureLevel.PLUGIN_STRUCTURE_WARNINGS,
            FailureLevel.MISSING_DEPENDENCIES,
            FailureLevel.INVALID_PLUGIN,
        )
    }
}

tasks.buildSearchableOptions {
    enabled = false
}

// Bundle native Rust binaries (`native/<os>-<arch>/{arbd,arb-cli,arb-tray}`) and Android
// `device-agent/*.dex.jar` into the plugin sandbox / ZIP when available so Android Studio users
// can install one single `arb-ide-plugin-*.zip` with zero terminal setup.
fun detectHostNativeSlug(): String {
    val osName = System.getProperty("os.name").lowercase()
    val osSlug = when {
        osName.contains("mac") || osName.contains("darwin") -> "macos"
        osName.contains("win") -> "windows"
        else -> "linux"
    }
    val archRaw = System.getProperty("os.arch").lowercase()
    val archSlug = when (archRaw) {
        "aarch64", "arm64" -> "arm64"
        "amd64", "x86_64", "x64" -> "x86_64"
        else -> archRaw
    }
    return "$osSlug-$archSlug"
}

val arbNativeSlug = providers.gradleProperty("arbNativeSlug").orElse(detectHostNativeSlug()).get()
val arbExeExt = if (arbNativeSlug.startsWith("windows-")) ".exe" else ""
val arbNativeDir = providers.gradleProperty("arbNativeDir").orNull?.let { file(it) }
    ?: listOf(
        file("../core/target/release"),
        file("../core/target/debug"),
    ).firstOrNull { dir -> dir.resolve("arbd$arbExeExt").isFile }
val arbDeviceAgentDir = (
    providers.gradleProperty("arbDeviceAgentDir").orNull
        ?: providers.gradleProperty("deviceAgentDir").orNull
    )?.let { file(it) }
    ?: file("../device-agent/build").takeIf { it.isDirectory }

tasks.prepareSandbox {
    val nativeSrc = arbNativeDir
    if (nativeSrc != null && nativeSrc.isDirectory) {
        from(nativeSrc) {
            include("arbd$arbExeExt", "arb-cli$arbExeExt", "arb-tray$arbExeExt")
            into("${pluginName.get()}/native/$arbNativeSlug")
            filePermissions {
                unix("rwxr-xr-x")
            }
        }
    }
    // G-M1: dual license + third-party notices travel with every plugin ZIP.
    from(rootProject.projectDir.parentFile) {
        include("LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md")
        into("${pluginName.get()}/licenses")
    }
    val agentSrc = arbDeviceAgentDir
    if (agentSrc != null && agentSrc.isDirectory) {
        from(agentSrc) {
            include("arb-companion.dex.jar", "replay-scrcpy-audio.dex.jar")
            into("${pluginName.get()}/device-agent")
        }
    }
}

tasks.buildPlugin {
    eachFile {
        if (relativePath.pathString.contains("/native/")) {
            permissions {
                unix("rwxr-xr-x")
            }
        }
    }
}

/**
 * Zero GPL/AGPL and complete third-party notices for everything the plugin ships at run time
 * (`runtimeClasspath`). Offline: it reads only the resolved, already cached JARs and the POM each
 * JAR embeds (`META-INF/maven/<group>/<name>/pom.xml`), never a repository. Every artifact must be
 * listed with its version and an approved license in the generated `gradle-runtime-inventory`
 * block of `THIRD_PARTY_NOTICES.md`; the report it writes feeds
 * `core/scripts/check-licenses.py --gradle-report` (which also regenerates that block).
 */
abstract class CheckRuntimeLicenses : DefaultTask() {
    /** `group:name:version=<jar path>` of every external runtime artifact. */
    @get:Input
    abstract val artifacts: ListProperty<String>

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val notices: RegularFileProperty

    @get:OutputFile
    abstract val report: RegularFileProperty

    @TaskAction
    fun check() {
        val copyleft = Regex("""general public license|\bA?L?GPL\b|affero""", RegexOption.IGNORE_CASE)
        val licenseName = Regex("""<license>\s*<name>\s*([^<]+?)\s*</name>""")
        val entries = artifacts.get().map { line ->
            val (coord, path) = line.split("=", limit = 2)
            val (group, name, version) = coord.split(":")
            val pom = ZipFile(path).use { zip ->
                zip.getEntry("META-INF/maven/$group/$name/pom.xml")?.let { e ->
                    zip.getInputStream(e).bufferedReader().readText()
                }
            }
            val licenses = pom?.let { text -> licenseName.findAll(text).map { it.groupValues[1] }.toList() } ?: emptyList()
            mapOf("group" to group, "name" to name, "version" to version, "pom_licenses" to licenses)
        }.sortedBy { "${it["group"]}:${it["name"]}:${it["version"]}" }
        report.get().asFile.apply {
            parentFile.mkdirs()
            writeText(
                groovy.json.JsonOutput.prettyPrint(
                    groovy.json.JsonOutput.toJson(mapOf("configuration" to "runtimeClasspath", "artifacts" to entries)),
                ) + "\n",
            )
        }

        val text = notices.get().asFile.readText().replace("\r\n", "\n")
        val block = Regex(
            """<!-- BEGIN GENERATED gradle-runtime-inventory[^>]*-->\n(.*?)<!-- END GENERATED gradle-runtime-inventory -->""",
            RegexOption.DOT_MATCHES_ALL,
        ).find(text)?.groupValues?.get(1)
            ?: throw GradleException("THIRD_PARTY_NOTICES.md has no gradle-runtime-inventory block")
        val recorded = Regex("""^\| `([^`]+)` \| ([^|]+?) \| (.+?) \|$""", RegexOption.MULTILINE).findAll(block)
            .associate { it.groupValues[1] to (it.groupValues[2].trim() to it.groupValues[3].trim()) }
        val problems = mutableListOf<String>()
        for (entry in entries) {
            val coord = "${entry["group"]}:${entry["name"]}"
            @Suppress("UNCHECKED_CAST")
            (entry["pom_licenses"] as List<String>).filter { copyleft.containsMatchIn(it) }
                .forEach { problems += "$coord ${entry["version"]}: forbidden GPL/AGPL/LGPL license '$it'" }
            val row = recorded[coord]
            when {
                row == null -> problems += "$coord ${entry["version"]} is not listed in THIRD_PARTY_NOTICES.md"
                row.first != entry["version"] -> problems += "$coord: THIRD_PARTY_NOTICES.md lists ${row.first}, runtime has ${entry["version"]}"
                copyleft.containsMatchIn(row.second) || row.second == "UNKNOWN" ->
                    problems += "$coord: THIRD_PARTY_NOTICES.md records license '${row.second}'"
            }
        }
        val present = entries.map { "${it["group"]}:${it["name"]}" }.toSet()
        (recorded.keys - present).forEach { problems += "THIRD_PARTY_NOTICES.md lists $it, which is not on the runtime classpath" }
        if (problems.isNotEmpty()) {
            throw GradleException(
                "runtime license check failed (regenerate with `python3 core/scripts/check-licenses.py --write-notices " +
                    "--gradle-report ide-plugin/build/reports/runtime-licenses.json`):\n" + problems.joinToString("\n"),
            )
        }
        logger.lifecycle("checkRuntimeLicenses: OK (${entries.size} runtime artifacts, 0 GPL/AGPL, all in THIRD_PARTY_NOTICES.md)")
    }
}

val checkRuntimeLicenses = tasks.register<CheckRuntimeLicenses>("checkRuntimeLicenses") {
    group = "verification"
    description = "Zero GPL/AGPL and THIRD_PARTY_NOTICES.md coverage for runtimeClasspath (offline)."
    artifacts.set(
        configurations.runtimeClasspath.flatMap { it.incoming.artifacts.resolvedArtifacts }.map { resolved ->
            resolved.mapNotNull { a ->
                (a.id.componentIdentifier as? ModuleComponentIdentifier)?.let { "${it.group}:${it.module}:${it.version}=${a.file.absolutePath}" }
            }.sorted()
        },
    )
    notices.set(rootProject.layout.projectDirectory.file("../THIRD_PARTY_NOTICES.md"))
    report.set(layout.buildDirectory.file("reports/runtime-licenses.json"))
}

tasks.check {
    dependsOn(checkRuntimeLicenses)
}

tasks.test {
    dependsOn(checkRuntimeLicenses)
    inputs.file(rootProject.file("../docs/specs/playback-s6-traces.json"))
    useJUnitPlatform()
    systemProperty("java.awt.headless", "true")
    inputs.files(rootProject.fileTree("../docs/specs") { include("*-table.json") })
    systemProperty("arb.repo.root", projectDir.parentFile.absolutePath)
    testLogging {
        events("passed", "skipped", "failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
