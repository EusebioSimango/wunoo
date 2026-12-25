package app.wunoo.device

import android.Manifest.permission
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.provider.ContactsContract.CommonDataKinds.Phone
import android.provider.ContactsContract.PhoneLookup
import android.telecom.TelecomManager
import android.telephony.SmsManager
import android.telephony.TelephonyCallback
import android.telephony.TelephonyManager
import androidx.core.content.ContextCompat
import app.wunoo.Wunoo
import uniffi.wunoo.CallPhase
import uniffi.wunoo.Contact
import uniffi.wunoo.Msg

/** Phone calls, text messages and contacts on behalf of the computer. */
@SuppressLint("MissingPermission") // Every use goes through `allowed`.
object Calls {
    private var number = ""
    private var ringerBefore: Int? = null

    private fun has(c: Context, p: String) =
        ContextCompat.checkSelfPermission(c, p) == PackageManager.PERMISSION_GRANTED

    private fun allowed(c: Context, peer: String, what: String, vararg p: String): Boolean {
        val ok = p.all { has(c, it) }
        if (!ok) Wunoo.send(Msg.Problem("Allow $what in Wunoo's settings on the phone first"), peer)
        return ok
    }

    fun reported(c: Context) = has(c, permission.READ_PHONE_STATE)

    /** Sent twice per change when the call log is readable; the second has the number. */
    fun onPhoneState(c: Context, i: Intent) {
        @Suppress("DEPRECATION")
        val n = i.getStringExtra(TelephonyManager.EXTRA_INCOMING_NUMBER)
        if (n == null && has(c, permission.READ_CALL_LOG)) return
        if (!n.isNullOrEmpty()) number = n
        val phase = when (i.getStringExtra(TelephonyManager.EXTRA_STATE)) {
            TelephonyManager.EXTRA_STATE_RINGING -> CallPhase.RINGING
            TelephonyManager.EXTRA_STATE_OFFHOOK -> CallPhase.ACTIVE
            else -> CallPhase.IDLE
        }
        // A busy phone delivers these late. Then the listener has already told the truth.
        @Suppress("DEPRECATION")
        if (direct != null && phase != phaseOf(c.getSystemService(TelephonyManager::class.java).callState)) return
        report(c, phase)
    }

    private fun phaseOf(state: Int) = when (state) {
        TelephonyManager.CALL_STATE_RINGING -> CallPhase.RINGING
        TelephonyManager.CALL_STATE_OFFHOOK -> CallPhase.ACTIVE
        else -> CallPhase.IDLE
    }

    private var direct: Any? = null

    /**
     * Hears about answering and hanging up without delay. Ringing is left to the broadcast,
     * which knows the number. Does nothing until allowed; may be called again.
     */
    fun listen(c: Context) {
        if (Build.VERSION.SDK_INT < 31 || direct != null || !reported(c)) return
        val l = object : TelephonyCallback(), TelephonyCallback.CallStateListener {
            override fun onCallStateChanged(state: Int) {
                val phase = phaseOf(state)
                if (phase != CallPhase.RINGING) report(c, phase)
            }
        }
        runCatching { c.getSystemService(TelephonyManager::class.java).registerTelephonyCallback(c.mainExecutor, l) }
            .onSuccess { direct = l }
            .onFailure { android.util.Log.w("wunoo", "cannot listen to calls", it) }
    }

    /** What was last told; null while there is no call. */
    private var current: Msg.Call? = null

    /** For a device that connects during a call. */
    fun send(peer: String) {
        current?.let { Wunoo.send(it, peer) }
    }

    /** Main thread. */
    private fun report(c: Context, phase: CallPhase) {
        val name = nameFor(c, number)
        val now = Msg.Call(phase, number, name).takeIf { phase != CallPhase.IDLE }
        if (now == current) return
        current = now
        Wunoo.broadcast(now ?: Msg.Call(phase, number, name))
        Wunoo.onCall(if (phase == CallPhase.ACTIVE) name.ifEmpty { number } else null)
        if (phase != CallPhase.RINGING) ringerBefore?.let {
            runCatching { c.getSystemService(AudioManager::class.java).ringerMode = it }
            ringerBefore = null
        }
        if (phase == CallPhase.IDLE) number = ""
    }

    private fun nameFor(c: Context, number: String): String {
        if (number.isEmpty() || !has(c, permission.READ_CONTACTS)) return ""
        val uri = Uri.withAppendedPath(PhoneLookup.CONTENT_FILTER_URI, Uri.encode(number))
        return c.contentResolver.query(uri, arrayOf(PhoneLookup.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }.orEmpty()
    }

    @Suppress("DEPRECATION") // The replacements are for default phone apps only.
    fun answer(c: Context, peer: String) {
        if (!allowed(c, peer, "calls", permission.ANSWER_PHONE_CALLS)) return
        c.getSystemService(TelecomManager::class.java).acceptRingingCall()
    }

    @Suppress("DEPRECATION")
    fun end(c: Context, peer: String) {
        if (!allowed(c, peer, "calls", permission.ANSWER_PHONE_CALLS)) return
        c.getSystemService(TelecomManager::class.java).endCall()
    }

    fun silence(c: Context) {
        val a = c.getSystemService(AudioManager::class.java)
        if (a.ringerMode != AudioManager.RINGER_MODE_NORMAL) return
        ringerBefore = a.ringerMode
        // Fully silent needs access to Do Not Disturb; vibrating does not.
        runCatching { a.ringerMode = AudioManager.RINGER_MODE_VIBRATE }
    }

    fun dial(c: Context, peer: String, number: String) {
        if (!allowed(c, peer, "calls", permission.CALL_PHONE)) return
        this.number = number
        c.getSystemService(TelecomManager::class.java).placeCall(Uri.fromParts("tel", number, null), null)
    }

    fun sendSms(c: Context, peer: String, number: String, text: String) {
        if (!allowed(c, peer, "text messages", permission.SEND_SMS)) return
        try {
            val sms = c.getSystemService(SmsManager::class.java)
            sms.sendMultipartTextMessage(number, null, sms.divideMessage(text), null, null)
        } catch (e: Exception) {
            Wunoo.send(Msg.Problem("The phone could not send the message: ${e.message}"), peer)
        }
    }

    fun contacts(c: Context, peer: String, id: UInt, query: String) {
        if (!has(c, permission.READ_CONTACTS)) {
            Wunoo.send(Msg.ContactsResult(id, emptyList()), peer)
            Wunoo.send(Msg.Problem("Allow contacts in Wunoo's settings on the phone first"), peer)
            return
        }
        val uri = Uri.withAppendedPath(Phone.CONTENT_FILTER_URI, Uri.encode(query))
        val columns = arrayOf(Phone.DISPLAY_NAME, Phone.NUMBER, Phone.TYPE, Phone.LABEL)
        val found = mutableListOf<Contact>()
        c.contentResolver.query(uri, columns, null, null, Phone.DISPLAY_NAME)?.use {
            while (it.moveToNext() && found.size < 30) {
                val label = Phone.getTypeLabel(c.resources, it.getInt(2), it.getString(3)).toString()
                found += Contact(it.getString(0).orEmpty(), it.getString(1).orEmpty(), label)
            }
        }
        // The same number often comes from several accounts.
        val unique = found.distinctBy { it.name to it.number.filter(Char::isDigit) }
        Wunoo.send(Msg.ContactsResult(id, unique), peer)
    }
}
