package app.wunoo.device

import app.wunoo.say
import android.bluetooth.BluetoothManager
import android.content.Context
import android.content.Intent
import android.provider.Settings
import app.wunoo.R
import app.wunoo.Wunoo
import uniffi.wunoo.Msg

/** Whether Bluetooth is on. Only that carries the sound of a call to a computer. */
object Bluetooth {
    private var told: Boolean? = null
    private var asked = false

    /** Null if this device has none. */
    private fun on(c: Context) = c.getSystemService(BluetoothManager::class.java)?.adapter?.isEnabled

    fun send(c: Context, peer: String) {
        on(c)?.let { Wunoo.send(Msg.Bluetooth(it), peer) }
    }

    /** It is being turned on or off, or is by now. */
    fun changed(c: Context) {
        val now = on(c) ?: return
        if (now == told) return
        told = now
        Wunoo.broadcast(Msg.Bluetooth(now))
        if (now && asked) Notices.cancelScreen(c)
        asked = false
    }

    /** Somebody wants to talk on that computer. No app may turn it on, so this leads to the switch. */
    fun ask(c: Context, peer: String) {
        if (on(c) != false) return send(c, peer)
        val title = say("Turn on Bluetooth to talk on {}", Wunoo.nameOf(peer))
        val page = Intent(Settings.ACTION_BLUETOOTH_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Screens.mayOpen(c) && runCatching { c.startActivity(page) }.isSuccess) Wunoo.toast(title)
        else {
            asked = true
            Notices.screen(c, title, say("Tap to get to the switch"), page, R.drawable.ic_bluetooth)
        }
    }
}
