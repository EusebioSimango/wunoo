package app.wunoo.device

import app.wunoo.say
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.telephony.SignalStrength
import android.telephony.SubscriptionManager
import android.telephony.TelephonyCallback
import android.telephony.TelephonyDisplayInfo
import android.telephony.TelephonyManager
import androidx.annotation.RequiresApi
import app.wunoo.Wunoo
import uniffi.wunoo.Msg

/** How well this phone hears its mobile network. Often that is how its other devices reach the internet, too. */
object Reception {
    private val main = Handler(Looper.getMainLooper())

    /** For the card that the data goes through. */
    private var ear: Pair<TelephonyManager, TelephonyCallback>? = null
    private var card = SubscriptionManager.INVALID_SUBSCRIPTION_ID
    private var bars = 0
    private var kind = ""
    private var last: Msg.Signal? = null
    private var due = false

    /** Does nothing until allowed; may be called again, also after another card took over. Main thread. */
    fun listen(c: Context) {
        if (Build.VERSION.SDK_INT < 31 || !Calls.reported(c) || !c.packageManager.hasSystemFeature(PackageManager.FEATURE_TELEPHONY)) return
        val now = SubscriptionManager.getActiveDataSubscriptionId()
            .takeIf { it != SubscriptionManager.INVALID_SUBSCRIPTION_ID } ?: SubscriptionManager.getDefaultDataSubscriptionId()
        if (ear != null && now == card) return
        ear?.let { (of, l) -> runCatching { of.unregisterTelephonyCallback(l) } }
        ear = null
        card = now
        val of = c.getSystemService(TelephonyManager::class.java).let { if (now < 0) it else it.createForSubscriptionId(now) }
        val l = Ear(c, of)
        runCatching { of.registerTelephonyCallback(c.mainExecutor, l) }
            .onSuccess { ear = of to l }
            .onFailure { android.util.Log.w("wunoo", "cannot hear how good the network is", it) }
    }

    @RequiresApi(31)
    private class Ear(val c: Context, val of: TelephonyManager) : TelephonyCallback(),
        TelephonyCallback.SignalStrengthsListener, TelephonyCallback.DisplayInfoListener, TelephonyCallback.ActiveDataSubscriptionIdListener {
        override fun onSignalStrengthsChanged(s: SignalStrength) {
            bars = s.level
            tell()
        }

        override fun onDisplayInfoChanged(i: TelephonyDisplayInfo) {
            kind = named(i).ifEmpty { if (missed()) say("No signal") else "" }
            tell()
        }

        override fun onActiveDataSubscriptionIdChanged(id: Int) = listen(c)

        /** It should hear one. */
        private fun missed() = of.simState == TelephonyManager.SIM_STATE_READY &&
            Settings.Global.getInt(c.contentResolver, Settings.Global.AIRPLANE_MODE_ON, 0) == 0
    }

    /** As people call it. */
    private fun named(i: TelephonyDisplayInfo) = when {
        i.overrideNetworkType in FIFTH -> "5G"
        else -> when (i.networkType) {
            TelephonyManager.NETWORK_TYPE_NR -> "5G"
            TelephonyManager.NETWORK_TYPE_LTE -> "4G"
            TelephonyManager.NETWORK_TYPE_UMTS, TelephonyManager.NETWORK_TYPE_HSDPA, TelephonyManager.NETWORK_TYPE_HSUPA,
            TelephonyManager.NETWORK_TYPE_HSPA, TelephonyManager.NETWORK_TYPE_HSPAP, TelephonyManager.NETWORK_TYPE_TD_SCDMA,
            TelephonyManager.NETWORK_TYPE_EVDO_0, TelephonyManager.NETWORK_TYPE_EVDO_A, TelephonyManager.NETWORK_TYPE_EVDO_B,
            TelephonyManager.NETWORK_TYPE_EHRPD -> "3G"
            TelephonyManager.NETWORK_TYPE_GPRS, TelephonyManager.NETWORK_TYPE_EDGE, TelephonyManager.NETWORK_TYPE_GSM,
            TelephonyManager.NETWORK_TYPE_CDMA, TelephonyManager.NETWORK_TYPE_1xRTT -> "2G"
            else -> ""
        }
    }

    private val FIFTH = setOf(
        TelephonyDisplayInfo.OVERRIDE_NETWORK_TYPE_NR_NSA, TelephonyDisplayInfo.OVERRIDE_NETWORK_TYPE_NR_ADVANCED,
    )

    /** On the move it changes all the time. */
    private fun tell() {
        if (due) return
        due = true
        main.postDelayed({
            due = false
            val m = Msg.Signal(if (kind == say("No signal")) 0u else bars.toUByte(), kind)
            if (m != last && (last != null || kind.isNotEmpty())) {
                last = m
                Wunoo.broadcast(m)
            }
        }, 1_500)
    }

    fun send(peer: String) {
        last?.takeIf { it.kind.isNotEmpty() }?.let { Wunoo.send(it, peer) }
    }
}
