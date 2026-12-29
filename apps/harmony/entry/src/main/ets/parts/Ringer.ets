import { audio } from '@kit.AudioKit';
import { vibrator } from '@kit.SensorServiceKit';

const RATE = 48000;

/** Two notes, again and again, as loud as an alarm, until somebody has found the device. */
export class Ringer {
  private out: audio.AudioRenderer | null = null;
  private at: number = 0;
  private wanted: boolean = false;

  async start(): Promise<void> {
    if (this.wanted) {
      return;
    }
    this.wanted = true;
    this.at = 0;
    const out = await audio.createAudioRenderer({
      streamInfo: {
        samplingRate: audio.AudioSamplingRate.SAMPLE_RATE_48000,
        channels: audio.AudioChannel.CHANNEL_1,
        sampleFormat: audio.AudioSampleFormat.SAMPLE_FORMAT_S16LE,
        encodingType: audio.AudioEncodingType.ENCODING_TYPE_RAW
      },
      rendererInfo: { usage: audio.StreamUsage.STREAM_USAGE_ALARM, rendererFlags: 0 }
    });
    // Somebody may have found it meanwhile.
    if (!this.wanted) {
      await out.release();
      return;
    }
    this.out = out;
    out.on('writeData', (to: ArrayBuffer) => {
      const dots = new Int16Array(to);
      for (let i = 0; i < dots.length; i++) {
        const t = this.at / RATE % 1.2;
        const note = t < 0.25 ? 880 : t < 0.5 ? 1174.7 : 0;
        const fades = Math.min(1, (t % 0.25) * 60, (0.25 - t % 0.25) * 60);
        dots[i] = note === 0 ? 0 : Math.round(Math.sin(2 * Math.PI * note * this.at / RATE) * fades * 26000);
        this.at += 1;
      }
    });
    await out.start();
    this.shake();
  }

  private shake(): void {
    if (!this.wanted) {
      return;
    }
    vibrator.startVibration({ type: 'time', duration: 500 }, { usage: 'alarm' }).catch(() => {
      // Not every device can.
    });
    setTimeout(() => this.shake(), 1200);
  }

  stop(): void {
    this.wanted = false;
    const out = this.out;
    this.out = null;
    out?.release().catch(() => {
      // It is gone already.
    });
  }
}
