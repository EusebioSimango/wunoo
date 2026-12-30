package app.wunoo.device

import app.wunoo.say
import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_STRONG
import android.hardware.biometrics.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import android.hardware.biometrics.BiometricPrompt
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import app.wunoo.Wunoo
import app.wunoo.mine
import uniffi.wunoo.Ability
import uniffi.wunoo.Msg

/** What the other devices can do with this phone: turn its light on and off, and lock it. */
object Abilities {
    private const val LIGHT = "light"
    const val LOCK = "lock"
    const val UNLOCK = "unlock"

    /** The camera with the light, once it is known. */
    @Volatile private var lamp: String? = null
    @Volatile private var shines = false

    /** Something uses that camera, and the light belongs to it for as long. */
    @Volatile private var taken = false

    /** Always the same one, or no two lists would be equal. */
    private val none = ByteArray(0)

    /** What the others know. */
    private var told = emptyList<Ability>()

    /** Asks the system for its cameras, which takes a moment. */
    fun watch(c: Context) {
        val cameras = c.getSystemService(CameraManager::class.java)
        val it = runCatching {
            cameras.cameraIdList.firstOrNull { id ->
                val k = cameras.getCameraCharacteristics(id)
                k[CameraCharacteristics.FLASH_INFO_AVAILABLE] == true && k[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK
            }
        }.getOrNull() ?: return
        lamp = it
        // Tells at once how it is.
        cameras.registerTorchCallback(object : CameraManager.TorchCallback() {
            override fun onTorchModeChanged(id: String, on: Boolean) = now(id, on, false)
            override fun onTorchModeUnavailable(id: String) = now(id, on = false, use = true)
        }, Handler(Looper.getMainLooper()))
    }

    private fun now(id: String, on: Boolean, use: Boolean) {
        if (id != lamp) return
        shines = on
        taken = use
        tell()
    }

    private fun offered() = buildList {
        if (lamp != null && !taken) add(Ability(LIGHT, say("Light"), LIGHT, on = shines, sure = false, prove = false, picture = none))
        if (Hands.on) add(Ability(LOCK, say("Lock"), LOCK, on = false, sure = false, prove = false, picture = none))
    }

    /** Whenever something about it may have changed. */
    @Synchronized
    fun tell() {
        val list = offered()
        if (list == told) return
        told = list
        Wunoo.broadcast(Msg.Abilities(list))
    }

    fun send(peer: String) = Wunoo.send(Msg.Abilities(offered()), peer)

    fun act(c: Context, peer: String, id: String) {
        val me = Wunoo.state.value.name
        when (id) {
            LIGHT -> try {
                c.getSystemService(CameraManager::class.java).setTorchMode(lamp ?: return, !shines)
            } catch (_: CameraAccessException) {
                Wunoo.send(Msg.Problem(say("Something on {} uses its light right now", me)), peer)
            }
            LOCK -> if (!Hands.lock()) Wunoo.send(Msg.Problem(say("{} did not lock", me)), peer)
        }
    }

    /** Whoever holds this phone shows with their finger or its code that it is theirs. */
    fun prove(from: Activity, why: String, done: () -> Unit, over: () -> Unit = {}) {
        if (!from.getSystemService(KeyguardManager::class.java).isDeviceSecure) {
            Wunoo.toast(say("Set a screen lock on this {} first", mine))
            return over()
        }
        BiometricPrompt.Builder(from).setTitle(why).setAllowedAuthenticators(BIOMETRIC_STRONG or DEVICE_CREDENTIAL).build()
            .authenticate(CancellationSignal(), from.mainExecutor, object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(r: BiometricPrompt.AuthenticationResult?) {
                    done()
                    over()
                }

                override fun onAuthenticationError(code: Int, text: CharSequence?) {
                    val left = code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED || code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED
                    if (!left) Wunoo.toast(text?.toString() ?: say("That did not work"))
                    over()
                }
            })
    }
}
