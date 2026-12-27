package app.wunoo.device

import android.Manifest.permission.BLUETOOTH_CONNECT
import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothClass.Device.Major
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothServerSocket
import android.bluetooth.BluetoothSocket
import android.content.Context
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.os.Build
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants.SHUT_RDWR
import android.util.Log
import app.wunoo.Wunoo
import app.wunoo.isOnline
import java.io.FileInputStream
import java.io.FileOutputStream
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.wunoo.DeviceKind
import uniffi.wunoo.Msg
import uniffi.wunoo.Peer

/**
 * Where no network leads to a device, Bluetooth may: this phone is no longer the hotspot of the
 * computer, or there is no Wi-Fi at all. What goes through it is the same as ever, only slower.
 */
@SuppressLint("MissingPermission") // See `adapter`.
object Near {
    /** By this a device finds Wunoo on another one. */
    private val LINK = UUID.fromString("8a6e2c1f-5b0d-4f53-9c67-77756e6f6f01")
    /** A computer looks first, as it has more power. */
    private const val FIRST = 8_000L
    /** With the phone in somebody's hand. */
    private const val NOW = 500L
    private const val MOST = 600_000L
    /** Each that is not there takes five seconds. */
    private const val TRIES = 3

    private val work = Executors.newCachedThreadPool()
    private var door: BluetoothServerSocket? = null

    /** When to look for one that is away, how long after the time before, and when that was. */
    private class Turn(var at: Long, var wait: Long, var last: Long = 0)

    /** Each has its own: another one may be away for good, and nobody is to wait for that one. */
    private val turns = HashMap<String, Turn>()
    private val news = Channel<Unit>(Channel.CONFLATED)
    private var looks = false

    fun may(c: Context) = Build.VERSION.SDK_INT < 31 || c.checkSelfPermission(BLUETOOTH_CONNECT) == PERMISSION_GRANTED

    fun exists(c: Context) = c.getSystemService(BluetoothManager::class.java)?.adapter != null

    private fun adapter(c: Context) =
        if (may(c)) c.getSystemService(BluetoothManager::class.java)?.adapter?.takeIf { it.isEnabled } else null

    /** How the others find this phone. Its address there no app gets to know. */
    fun tell(c: Context, peer: String) {
        adapter(c)?.name?.let { Wunoo.send(Msg.InBluetooth(it, ""), peer) }
    }

    /** Bluetooth was turned on, or this app may use it now. */
    fun open(c: Context) {
        val a = adapter(c) ?: return
        a.name?.let { Wunoo.broadcast(Msg.InBluetooth(it, "")) }
        synchronized(this) {
            if (door != null) return
            // Whoever connects still has to show that it belongs to the user, as over any network.
            door = runCatching { a.listenUsingInsecureRfcommWithServiceRecord("Wunoo", LINK) }
                .onFailure { Log.w("wunoo", "nobody can come by Bluetooth", it) }.getOrNull() ?: return
        }
        val d = door ?: return
        work.execute {
            // Until Bluetooth is turned off.
            runCatching { while (true) d.accept().let { s -> work.execute { carry(s, null) } } }
            synchronized(this) { if (door === d) door = null }
        }
        look(c, true)
    }

    /** Looks for those that are away, as long as there are any. [soon]: somebody is about to need them. */
    @Synchronized
    fun look(c: Context, soon: Boolean) {
        val now = SystemClock.elapsedRealtime()
        val away = away()
        val new = away.filter { d -> turns[d.id].let { it == null || soon && now - it.last > 10_000 } }
        if (away.isEmpty() || new.isEmpty() && looks || adapter(c) == null) return
        val first = if (soon) NOW else FIRST
        for (d in new) turns[d.id] = Turn(now + first, first)
        news.trySend(Unit)
        if (looks) return
        looks = true
        Wunoo.scope.launch(Dispatchers.IO) {
            while (true) {
                val (a, d, wait) = next(c) ?: break
                if (wait > 0) withTimeoutOrNull(wait) { news.receive() } else dial(a, d)
            }
        }
    }

    private fun away(): List<Peer> {
        val away = Wunoo.state.value.paired.filter { !it.isOnline }
        turns.keys.retainAll(away.mapTo(HashSet()) { it.id })
        return away
    }

    /** Whom to look for next, and in how long. Nobody if all are there, or Bluetooth is off. */
    @Synchronized
    private fun next(c: Context): Triple<BluetoothAdapter, Peer, Long>? {
        val a = adapter(c)
        val (d, t) = away().mapNotNull { d -> turns[d.id]?.let { d to it } }.minByOrNull { it.second.at } ?: (null to null)
        if (a == null || d == null || t == null) {
            looks = false
            return null
        }
        val now = SystemClock.elapsedRealtime()
        if (t.at > now) return Triple(a, d, t.at - now)
        t.last = now
        t.wait = (t.wait * 2).coerceIn(FIRST, MOST)
        t.at = now + t.wait
        return Triple(a, d, 0)
    }

    /**
     * Those that are paired with this phone by Bluetooth and may be the one, the likeliest first: by
     * what it has said about itself, or by its name in Wunoo. Without any of that, anything of its
     * kind may be the one, unless it is known to be another one. Whoever it is, it has to show that it
     * is the right one.
     */
    private fun find(all: Collection<BluetoothDevice>, d: Peer): List<BluetoothDevice> {
        val told = Wunoo.inBluetooth(d.id)
        val others = Wunoo.state.value.paired.filter { it.id != d.id }.mapNotNull { Wunoo.inBluetooth(it.id) }
        val kind = when (d.kind) {
            DeviceKind.PHONE, DeviceKind.TABLET -> Major.PHONE
            DeviceKind.LAPTOP, DeviceKind.DESKTOP -> Major.COMPUTER
        }
        fun likely(b: BluetoothDevice) = when {
            told != null && b.address.equals(told.address, true) -> 0
            told != null && b.name.equals(told.name, true) -> 1
            b.name.equals(d.name, true) -> 2
            others.any { b.address.equals(it.address, true) || b.name.equals(it.name, true) } -> null
            told == null && b.bluetoothClass?.majorDeviceClass == kind -> 3
            else -> null
        }
        return all.mapNotNull { b -> likely(b)?.let { it to b } }.sortedBy { it.first }.map { it.second }.take(TRIES)
    }

    /** Takes some seconds, and longer if it is not around. */
    private fun dial(a: BluetoothAdapter, d: Peer) {
        for (there in find(a.bondedDevices, d)) {
            val s = there.createInsecureRfcommSocketToServiceRecord(LINK)
            val got = runCatching { s.connect() }
            Log.d("wunoo", "looked for ${d.name} by Bluetooth: ${got.exceptionOrNull()?.message ?: "it is there"}")
            if (got.isFailure) {
                runCatching { s.close() }
                continue
            }
            // If it is another one, this ends at once.
            val begun = SystemClock.elapsedRealtime()
            work.submit { carry(s, d.id) }.runCatching { get(4, TimeUnit.SECONDS) }
            if (SystemClock.elapsedRealtime() - begun >= 4000) return
        }
    }

    /** Passes on what comes from either side, until one of them ends. */
    private fun carry(far: BluetoothSocket, peer: String?) {
        val (here, there) = ParcelFileDescriptor.createSocketPair()
        val fd = here.fileDescriptor
        far.use {
            here.use {
                Wunoo.link(there.detachFd(), peer)
                val back = work.submit {
                    runCatching { far.inputStream.copyTo(FileOutputStream(fd), 4096) }
                    // Wakes up the other direction.
                    runCatching { Os.shutdown(fd, SHUT_RDWR) }
                }
                runCatching { FileInputStream(fd).copyTo(far.outputStream, 4096) }
                runCatching { far.close() }
                runCatching { back.get() }
            }
        }
    }
}
