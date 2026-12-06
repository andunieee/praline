package dev.praline.wallet

import android.Manifest
import android.app.NativeActivity
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.nfc.NfcAdapter
import android.nfc.Tag
import android.nfc.tech.IsoDep
import android.os.Build
import android.os.Bundle
import android.util.Size
import android.view.ViewGroup
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

private const val APP_BACKGROUND = 0xFF0D0D10.toInt()
private const val CAMERA_REQUEST = 1

/** SELECT of the NDEF Tag Application of an NFC Forum Type 4 tag, by its AID. */
private val SELECT_NDEF_APP = byteArrayOf(
    0x00, 0xA4.toByte(), 0x04, 0x00, 0x07, 0xD2.toByte(), 0x76, 0x00, 0x00, 0x85.toByte(), 0x01, 0x01, 0x00,
)
private val CC_FILE = byteArrayOf(0xE1.toByte(), 0x03)
private val NDEF_FILE = byteArrayOf(0xE1.toByte(), 0x04)
/** The most a write sends at once: what a Numo terminal advertises, kept to for any tag. */
private const val WRITE_CHUNK = 52

/** The activity's lifecycle, for CameraX: a NativeActivity has none of its own. */
private class CameraLifecycle : LifecycleOwner {
    private val registry = LifecycleRegistry(this)
    override val lifecycle: Lifecycle get() = registry

    fun moveTo(state: Lifecycle.State) {
        registry.currentState = state
    }
}

class MainActivity : NativeActivity() {
    private val cameraLifecycle = CameraLifecycle()
    private lateinit var cameraThread: ExecutorService
    private var cameraProvider: ProcessCameraProvider? = null
    /** Whether the app wants the camera on: it can be asked to stop before it has started. */
    private var cameraWanted = false
    private lateinit var textInput: TextInputView
    /** Whether the app wants NFC reader mode on, kept across pauses. */
    private var nfcWanted = false
    /** The NDEF file to write to the next tag tapped, instead of reading it. */
    @Volatile
    private var nfcWrite: ByteArray? = null

    @Suppress("DEPRECATION")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        cameraLifecycle.moveTo(Lifecycle.State.CREATED)
        cameraThread = Executors.newSingleThreadExecutor()

        // NativeActivity loads the library with dlopen, which the JVM does not
        // know about. Register it so `nativeSetInsets` can be resolved.
        System.loadLibrary("praline")

        // Edge-to-edge. NativeActivity hands the native window the whole
        // surface, so the insets are sent to Rust and applied as UI padding.
        window.setBackgroundDrawable(ColorDrawable(APP_BACKGROUND))
        WindowCompat.setDecorFitsSystemWindows(window, false)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            window.statusBarColor = Color.TRANSPARENT
            window.navigationBarColor = Color.TRANSPARENT
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }

        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { _, insets ->
            val density = resources.displayMetrics.density
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or
                    WindowInsetsCompat.Type.displayCutout()
            )
            // The keyboard is reported apart: it covers the dock instead of pushing it up. Its
            // inset can linger once it is gone, so only a visible one counts.
            val ime = if (insets.isVisible(WindowInsetsCompat.Type.ime())) {
                insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
            } else {
                0
            }
            nativeSetInsets(
                bars.left / density,
                bars.top / density,
                bars.right / density,
                bars.bottom / density,
                ime / density,
            )
            insets
        }

        // Touches go straight to Rust, so the view keeps the focus and the keyboard types in it.
        textInput = TextInputView(this)
        addContentView(textInput, ViewGroup.LayoutParams(1, 1))
        textInput.requestFocus()
    }

    /** Gives the keyboard an empty text, for an input that just got the focus. Called from Rust. */
    fun restartTextInput() = textInput.restart()

    /**
     * Puts the app in the background, for the back button on the first screen. Called from Rust:
     * the back key reaches it as handled, so Android does nothing of its own. Finishing instead
     * would end the process (see [onDestroy]) and open the wallet anew next time.
     */
    fun leave() = runOnUiThread { moveTaskToBack(true) }

    private external fun nativeSetInsets(
        left: Float,
        top: Float,
        right: Float,
        bottom: Float,
        keyboard: Float,
    )

    override fun onResume() {
        super.onResume()
        cameraLifecycle.moveTo(Lifecycle.State.RESUMED)
        if (nfcWanted) enableReader()
    }

    override fun onPause() {
        cameraLifecycle.moveTo(Lifecycle.State.CREATED)
        NfcAdapter.getDefaultAdapter(this)?.disableReaderMode(this)
        super.onPause()
    }

    override fun onDestroy() {
        cameraLifecycle.moveTo(Lifecycle.State.DESTROYED)
        cameraThread.shutdown()
        super.onDestroy()
        // winit builds one event loop per process and never tears it down when Android
        // destroys the Activity. If the process survives, the next launch fails to build
        // the loop (RecreationAttempt) and the Activity closes right after opening. End
        // the process so the next launch starts clean. Configuration changes are handled
        // by the manifest, so this only runs when the Activity is really going away.
        if (!isChangingConfigurations) {
            android.os.Process.killProcess(android.os.Process.myPid())
        }
    }

    /** Starts sending camera frames to Rust, asking for the camera first if needed. Called from Rust. */
    fun startCamera() = runOnUiThread {
        cameraWanted = true
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            bindCamera()
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA_REQUEST)
        }
    }

    /** Stops the camera. Called from Rust. */
    fun stopCamera() = runOnUiThread {
        cameraWanted = false
        cameraProvider?.unbindAll()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != CAMERA_REQUEST || !cameraWanted) return
        if (grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED) {
            bindCamera()
        } else {
            nativeOnCameraError("Praline needs the camera to scan. Allow it in the app's settings.")
        }
    }

    private fun bindCamera() {
        val future = ProcessCameraProvider.getInstance(this)
        future.addListener({
            if (!cameraWanted) return@addListener
            val provider = try {
                future.get()
            } catch (e: Exception) {
                nativeOnCameraError("The camera could not be opened.")
                return@addListener
            }
            cameraProvider = provider

            // Small frames: they are copied to Rust, shown in a small square and decoded.
            val resolution = ResolutionSelector.Builder()
                .setResolutionStrategy(
                    ResolutionStrategy(
                        Size(640, 480),
                        ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER,
                    )
                )
                .build()
            val analysis = ImageAnalysis.Builder()
                .setResolutionSelector(resolution)
                .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                .setOutputImageFormat(ImageAnalysis.OUTPUT_IMAGE_FORMAT_RGBA_8888)
                .build()
            analysis.setAnalyzer(cameraThread) { image ->
                image.use {
                    val plane = it.planes[0]
                    nativeOnCameraFrame(
                        plane.buffer,
                        it.width,
                        it.height,
                        plane.rowStride,
                        it.imageInfo.rotationDegrees,
                    )
                }
            }

            provider.unbindAll()
            try {
                provider.bindToLifecycle(cameraLifecycle, CameraSelector.DEFAULT_BACK_CAMERA, analysis)
            } catch (e: Exception) {
                nativeOnCameraError("This device has no camera to scan with.")
            }
        }, ContextCompat.getMainExecutor(this))
    }

    private external fun nativeOnCameraFrame(
        buffer: java.nio.ByteBuffer,
        width: Int,
        height: Int,
        rowStride: Int,
        rotation: Int,
    )

    private external fun nativeOnCameraError(message: String)

    /** Starts reading the tags tapped. Called from Rust. */
    fun startNfc() = runOnUiThread {
        nfcWanted = true
        enableReader()
    }

    /** Stops reading tags. Called from Rust. */
    fun stopNfc() = runOnUiThread {
        nfcWanted = false
        nfcWrite = null
        NfcAdapter.getDefaultAdapter(this)?.disableReaderMode(this)
    }

    /** Writes `file`, a whole NDEF file, to the next tag tapped. Called from Rust. */
    fun writeNfc(file: ByteArray) {
        nfcWrite = file
    }

    /** Reads the next tag tapped instead of writing it. Called from Rust. */
    fun cancelNfcWrite() {
        nfcWrite = null
    }

    private fun enableReader() {
        val adapter = NfcAdapter.getDefaultAdapter(this) ?: return
        val flags = NfcAdapter.FLAG_READER_NFC_A or NfcAdapter.FLAG_READER_NFC_B or
            NfcAdapter.FLAG_READER_SKIP_NDEF_CHECK
        try {
            adapter.enableReaderMode(this, ::onTag, flags, null)
        } catch (e: IllegalStateException) {
            // Not in the foreground: onResume turns it on.
        }
    }

    /** A tag was tapped: its NDEF file is read, or written when a write is waiting. On a binder thread. */
    private fun onTag(tag: Tag) {
        val iso = IsoDep.get(tag) ?: return
        val write = nfcWrite
        try {
            iso.connect()
            iso.timeout = 5000
            transceive(iso, SELECT_NDEF_APP)
            if (write != null) {
                writeNdef(iso, write)
                // Written once: a later tap reads again.
                if (nfcWrite === write) nfcWrite = null
                nativeOnNfcWritten("")
            } else {
                nativeOnNfcRead(readNdef(iso))
            }
        } catch (e: Exception) {
            if (write != null) {
                nativeOnNfcWritten("The terminal could not be written to. Hold the phone to it again.")
            }
        } finally {
            try {
                iso.close()
            } catch (e: Exception) {
            }
        }
    }

    /** The NDEF message of a Type 4 tag, read in pieces no larger than its CC file allows. */
    private fun readNdef(iso: IsoDep): ByteArray {
        select(iso, CC_FILE)
        val cc = readBinary(iso, 0, 15)
        val maxRead = (((cc[3].toInt() and 0xFF) shl 8) or (cc[4].toInt() and 0xFF)).coerceIn(1, 0xFF)
        select(iso, NDEF_FILE)
        val nlen = readBinary(iso, 0, 2)
        val length = ((nlen[0].toInt() and 0xFF) shl 8) or (nlen[1].toInt() and 0xFF)
        val message = java.io.ByteArrayOutputStream(length)
        var offset = 2
        while (offset < length + 2) {
            val part = readBinary(iso, offset, minOf(maxRead, length + 2 - offset))
            if (part.isEmpty()) break
            message.write(part)
            offset += part.size
        }
        return message.toByteArray()
    }

    /** Writes `file` to the NDEF file: its length cleared first and set last, so the tag never holds half a message. */
    private fun writeNdef(iso: IsoDep, file: ByteArray) {
        select(iso, NDEF_FILE)
        updateBinary(iso, 0, byteArrayOf(0, 0))
        var offset = 2
        while (offset < file.size) {
            val end = minOf(offset + WRITE_CHUNK, file.size)
            updateBinary(iso, offset, file.copyOfRange(offset, end))
            offset = end
        }
        updateBinary(iso, 0, file.copyOfRange(0, 2))
    }

    private fun select(iso: IsoDep, file: ByteArray) =
        transceive(iso, byteArrayOf(0x00, 0xA4.toByte(), 0x00, 0x0C, 0x02) + file)

    private fun readBinary(iso: IsoDep, offset: Int, length: Int): ByteArray =
        transceive(iso, byteArrayOf(0x00, 0xB0.toByte(), (offset shr 8).toByte(), offset.toByte(), length.toByte()))

    private fun updateBinary(iso: IsoDep, offset: Int, data: ByteArray) {
        transceive(
            iso,
            byteArrayOf(0x00, 0xD6.toByte(), (offset shr 8).toByte(), offset.toByte(), data.size.toByte()) + data,
        )
    }

    /** Sends `apdu` and returns the response's data, or throws unless it ends in 90 00. */
    private fun transceive(iso: IsoDep, apdu: ByteArray): ByteArray {
        val response = iso.transceive(apdu)
        val n = response.size
        if (n < 2 || response[n - 2] != 0x90.toByte() || response[n - 1] != 0x00.toByte()) {
            throw java.io.IOException("the tag refused the command")
        }
        return response.copyOfRange(0, n - 2)
    }

    private external fun nativeOnNfcRead(message: ByteArray)

    private external fun nativeOnNfcWritten(error: String)
}
