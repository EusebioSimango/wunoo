package app.wunoo

import android.app.Service
import android.bluetooth.BluetoothAdapter
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.database.ContentObserver
import android.media.AudioManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.telephony.TelephonyManager
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Bluetooth
import app.wunoo.device.Calls
import app.wunoo.device.Elsewhere
import app.wunoo.device.Near
import app.wunoo.device.Notices
import app.wunoo.device.Reception
import uniffi.wunoo.Msg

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

        override fun onLost(n: Network) {
            if (n != network) return
            network = null
            Wunoo.addressesChanged()
        }
    }

    private val screen = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            when (i.action) {
                Intent.ACTION_SCREEN_ON -> {
                    listen(true)
                    Wunoo.reconnect()
                    Near.look(c, true)
                }
                Intent.ACTION_SCREEN_OFF -> listen(false)
                Intent.ACTION_BATTERY_CHANGED -> PhoneState.battery(i)
                TelephonyManager.ACTION_PHONE_STATE_CHANGED -> Calls.onPhoneState(c, i)
                BluetoothAdapter.ACTION_STATE_CHANGED -> {
                    Bluetooth.changed(c)
                    Near.open(c)
                }
                // The hotspot of this phone comes or goes.
                HOTSPOT -> Wunoo.addressesChanged()
            }
        }
    }

    private val volume = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(self: Boolean) = Loudness.changed(this@LinkService)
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
        contentResolver.registerContentObserver(Settings.System.CONTENT_URI, true, volume)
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
            addAction(BluetoothAdapter.ACTION_STATE_CHANGED)
            addAction(HOTSPOT)
        }
        // These are all sent by the system.
        ContextCompat.registerReceiver(this, screen, filter, ContextCompat.RECEIVER_EXPORTED)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        Calls.listen(this)
        Reception.listen(this)
        Near.open(this)
        Notices.updateLink(this, Wunoo.state.value)
        return START_STICKY
    }

    override fun onDestroy() {
        listen(false)
        unregisterReceiver(screen)
        contentResolver.unregisterContentObserver(volume)
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(networks)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        private var shown: Any? = null
        private const val HOTSPOT = "android.net.wifi.WIFI_AP_STATE_CHANGED"

        /** Starts, refreshes or stops the service to match what is paired. Any thread. */
        fun update(context: Context) = main.post { refresh(context) }

        private val main = Handler(Looper.getMainLooper())

        private fun refresh(context: Context) {
            val s = Wunoo.state.value
            // The system may have started it just now, for the devices that are about to be known.
            if (!s.known) return
            val intent = Intent(context, LinkService::class.java)
            if (s.paired.isEmpty()) {
                shown = null
                HomeWidget.update(context)
                context.stopService(intent)
                return
            }
            // Batteries, positions and the like are not worth a refresh.
            val here = s.here.firstOrNull()
            val now = listOf(s.call, s.callSound, s.callAt, Wunoo.talkers(s).map { it.id }.takeIf { s.call != null }, s.online.map { it.name }, here?.title, here?.playing, Elsewhere.list().map { it.look })
            if (now == shown) return
            shown = now
            Notices.updateOthers(context)
            HomeWidget.update(context)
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

/** The media volume, which other devices can see and set. */
object Loudness {
    private var last = -1

    private fun manager(c: Context) = c.getSystemService(AudioManager::class.java)

    fun now(c: Context) = manager(c).run {
        getStreamVolume(AudioManager.STREAM_MUSIC) * 100 / getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1)
    }

    fun changed(c: Context) {
        val v = now(c)
        if (v == last) return
        last = v
        Wunoo.broadcast(Msg.Volume(v.toUByte()))
    }

    fun set(c: Context, percent: Int) = with(manager(c)) {
        val max = getStreamMaxVolume(AudioManager.STREAM_MUSIC)
        val before = getStreamVolume(AudioManager.STREAM_MUSIC)
        var to = (percent.coerceIn(0, 100) * max + 50) / 100
        // This phone has fewer steps than 100. A small change is still a change.
        val was = before * 100 / max
        if (to == before && percent != was) to = (before + if (percent > was) 1 else -1).coerceIn(0, max)
        runCatching { setStreamVolume(AudioManager.STREAM_MUSIC, to, AudioManager.FLAG_SHOW_UI) }
        changed(c)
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
    override fun onReceive(context: Context, intent: Intent) {
        LinkService.update(context)
    }
}
