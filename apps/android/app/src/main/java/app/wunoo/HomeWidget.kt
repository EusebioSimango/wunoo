package app.wunoo

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.view.Gravity
import android.view.View
import android.widget.RemoteViews
import app.wunoo.device.Elsewhere
import app.wunoo.device.Notices

/** On the home screen: what plays, on whichever device, and the button that moves it. */
class HomeWidget : AppWidgetProvider() {
    override fun onUpdate(c: Context, m: AppWidgetManager, ids: IntArray) = update(c)

    companion object {
        private const val FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        private const val THERE_INK = 0xFF2A1C00.toInt()
        private const val HERE_INK = 0xFFFFFFFF.toInt()
        private const val PLAIN_INK = 0xFF12152A.toInt()

        fun canPin(c: Context) = AppWidgetManager.getInstance(c)?.isRequestPinAppWidgetSupported == true

        fun pin(c: Context) {
            AppWidgetManager.getInstance(c)?.requestPinAppWidget(ComponentName(c, HomeWidget::class.java), null, null)
        }

        /** Main thread only. */
        fun update(c: Context) {
            val m = AppWidgetManager.getInstance(c) ?: return
            val me = ComponentName(c, HomeWidget::class.java)
            if (m.getAppWidgetIds(me).isNotEmpty()) m.updateAppWidget(me, draw(c, Wunoo.state.value))
        }

        private fun draw(c: Context, s: WunooState): RemoteViews {
            val v = RemoteViews(c.packageName, R.layout.widget)
            val there = Elsewhere.list().firstOrNull()
            val here = s.here.firstOrNull()?.takeIf { s.online.isNotEmpty() }
            fun quick(what: String) = PendingIntent.getActivity(c, "w$what".hashCode(), QuickActivity.intent(c, what), FLAGS)
            fun does(what: String, device: String?) = PendingIntent.getBroadcast(
                c, "w$what|$device".hashCode(),
                Intent(c, ActionReceiver::class.java).setAction(what).putExtra("device", device), FLAGS,
            )
            // The colour says where it plays, as it does everywhere else. With a cover, that fills
            // the widget, and the button keeps the colour of where it goes.
            fun look(fill: Int, plain: Int, title: String, line: String, cover: Bitmap?) {
                val ink = if (cover == null) plain else HERE_INK
                v.setInt(android.R.id.background, "setBackgroundResource", fill)
                for (id in intArrayOf(R.id.title, R.id.line, R.id.second)) v.setTextColor(id, ink)
                v.setInt(R.id.play, "setColorFilter", ink)
                v.setTextViewText(R.id.title, title)
                v.setTextViewText(R.id.line, line)
                for (id in intArrayOf(R.id.cover, R.id.shade)) v.setViewVisibility(id, if (cover == null) View.GONE else View.VISIBLE)
                v.setInt(R.id.what, "setGravity", if (cover == null) Gravity.CENTER_VERTICAL else Gravity.BOTTOM)
                v.setInt(R.id.second, "setBackgroundResource", if (cover == null) R.drawable.widget_pill_soft else R.drawable.widget_pill_glass)
                if (cover != null) v.setImageViewBitmap(R.id.cover, cover)
            }
            v.setOnClickPendingIntent(android.R.id.background, Notices.app(c))
            v.setOnClickPendingIntent(R.id.second, quick(QuickActivity.FILES))
            val playing = if (there != null && (there.player.playing || here?.playing != true)) there.player else here
            v.setViewVisibility(R.id.play, if (playing == null) View.GONE else View.VISIBLE)
            v.setViewVisibility(R.id.move, if (playing == null) View.GONE else View.VISIBLE)
            if (playing != null) {
                v.setImageViewResource(R.id.play, if (playing.playing) R.drawable.ic_pause else R.drawable.ic_play)
                v.setContentDescription(R.id.play, if (playing.playing) say("Pause") else say("Play"))
            }
            when {
                playing == null -> {
                    val on = s.online.map { it.name }.sorted()
                    val alone = s.known && s.paired.isEmpty()
                    look(
                        R.drawable.widget_plain, PLAIN_INK,
                        when (on.size) {
                            0 -> if (alone) say("No device yet") else say("Looking for your devices")
                            1, 2 -> and(on)
                            else -> say("{} devices connected", on.size)
                        },
                        if (alone) say("Open Wunoo to pair one") else say("Nothing is playing"), null,
                    )
                }
                there != null && playing === there.player -> {
                    look(R.drawable.widget_there, THERE_INK, playing.title, there.line, there.art)
                    v.setInt(R.id.move, "setBackgroundResource", R.drawable.widget_pill_here)
                    v.setTextColor(R.id.move, HERE_INK)
                    v.setTextViewText(R.id.move, say("Continue here"))
                    v.setOnClickPendingIntent(R.id.play, does(ActionReceiver.PLAY_PAUSE, there.device))
                    v.setOnClickPendingIntent(R.id.move, does(ActionReceiver.HERE, there.device))
                }
                else -> {
                    val art = playing.art?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
                    look(R.drawable.widget_here, HERE_INK, playing.title, say("On this {}", mine), art)
                    v.setInt(R.id.move, "setBackgroundResource", R.drawable.widget_pill_there)
                    v.setTextColor(R.id.move, THERE_INK)
                    v.setTextViewText(R.id.move, s.online.singleOrNull()?.let { say("Continue on {}", it.name) } ?: say("Continue on…"))
                    v.setOnClickPendingIntent(R.id.play, does(ActionReceiver.PLAY_PAUSE, null))
                    v.setOnClickPendingIntent(R.id.move, quick(QuickActivity.CONTINUE))
                }
            }
            return v
        }
    }
}
