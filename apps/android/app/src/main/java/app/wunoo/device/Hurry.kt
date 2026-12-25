package app.wunoo.device

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Process
import java.io.File

/** Pictures of a screen come and go without a pause for as long as this lasts. */
class Hurry(c: Context) {
    // Between two pictures Wi-Fi would nap, for a tenth of a second and more.
    private val wifi = c.applicationContext.getSystemService(WifiManager::class.java)
        .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "wunoo:screen").apply { setReferenceCounted(false) }

    fun begin() {
        wifi.acquire()
        first(true)
    }

    fun end() {
        wifi.release()
        first(false)
    }

    /** The threads of the network get their turn before others. New ones are like those that begin them. */
    private fun first(on: Boolean) = File("/proc/self/task").listFiles().orEmpty().forEach {
        runCatching {
            if (File(it, "comm").readText().trim() == "wunoo-net") Process.setThreadPriority(
                it.name.toInt(), if (on) Process.THREAD_PRIORITY_URGENT_DISPLAY else Process.THREAD_PRIORITY_DEFAULT,
            )
        }
    }
}
