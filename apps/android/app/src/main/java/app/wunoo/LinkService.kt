package app.wunoo

import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.IBinder
import android.os.PowerManager
import android.telephony.TelephonyManager
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Calls
import app.wunoo.device.Notices
import uniffi.wunoo.Msg
import uniffi.wunoo.PeerStatus

/** Keeps the connection while the app is not on screen. Runs only if something is paired. */
class LinkService : Service() {
    private var multicast: WifiManager.MulticastLock? = null
    private var network: Network? = null

    private val networks = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(n: Network) {
            val first = network == null
            if (n == network) return
            network = n
            if (first) Wunoo.reconnect() else Wunoo.networkChanged()
        }
    }

    private val screen = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            when (i.action) {
                Intent.ACTION_SCREEN_ON -> {
                    listen(true)
                    Wunoo.reconnect()
                }
                Intent.ACTION_SCREEN_OFF -> listen(false)
                Intent.ACTION_BATTERY_CHANGED -> PhoneState.battery(i)
                TelephonyManager.ACTION_PHONE_STATE_CHANGED -> Calls.onPhoneState(c, i)
            }
        }
    }

    /** Hearing other devices announce themselves costs battery; only worth it in use. */
    private fun listen(on: Boolean) {
        multicast?.let { if (on && !it.isHeld) it.acquire() else if (!on && it.isHeld) it.release() }
    }

    override fun onCreate() {
        super.onCreate()
        ServiceCompat.startForeground(
            this, Notices.ID_LINK, Notices.link(this, Wunoo.state.value),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
        )
        multicast = getSystemService(WifiManager::class.java)
            .createMulticastLock("wunoo").apply { setReferenceCounted(false) }
        listen(getSystemService(PowerManager::class.java).isInteractive)
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .build()
        getSystemService(ConnectivityManager::class.java).registerNetworkCallback(request, networks)
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
            addAction(Intent.ACTION_BATTERY_CHANGED)
            addAction(TelephonyManager.ACTION_PHONE_STATE_CHANGED)
        }
        // These are all sent by the system.
        ContextCompat.registerReceiver(this, screen, filter, ContextCompat.RECEIVER_EXPORTED)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        Notices.updateLink(this, Wunoo.state.value)
        return START_STICKY
    }

    override fun onDestroy() {
        listen(false)
        unregisterReceiver(screen)
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(networks)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        private var shown: Any? = null

        /** Starts, refreshes or stops the service to match what is paired. */
        fun update(context: Context) {
            val s = Wunoo.state.value
            val intent = Intent(context, LinkService::class.java)
            if (s.paired.isEmpty()) {
                shown = null
                context.stopService(intent)
                return
            }
            // Battery changes on the other side are not worth a refresh.
            val now = s.paired.filter { it.status == PeerStatus.CONNECTED }.map { it.name } to s.paired.size
            if (now == shown) return
            shown = now
            try {
                ContextCompat.startForegroundService(context, intent)
            } catch (e: IllegalStateException) {
                // Not allowed from the background; it starts with the next app launch.
                shown = null
                android.util.Log.w("wunoo", "service start refused: ${e.message}")
            }
        }
    }
}

object PhoneState {
    private var last: Msg.Battery? = null

    fun battery(i: Intent) {
        val scale = i.getIntExtra(BatteryManager.EXTRA_SCALE, 100).coerceAtLeast(1)
        val percent = i.getIntExtra(BatteryManager.EXTRA_LEVEL, 0) * 100 / scale
        val m = Msg.Battery(percent.toUByte(), i.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0)
        if (m != last) {
            last = m
            Wunoo.broadcast(m)
        }
    }

    fun send(peer: String) {
        last?.let { Wunoo.send(it, peer) }
    }
}

class BootReceiver : BroadcastReceiver() {
    // Creating the process already started Wunoo; the service follows from its state.
    override fun onReceive(context: Context, intent: Intent) = LinkService.update(context)
}
