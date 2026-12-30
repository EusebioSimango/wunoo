import { avSession } from '@kit.AVSessionKit';
import { common } from '@kit.AbilityKit';
import { say } from './Say';

/**
 * This device plays what another one does, at the same moment as all that play along. It belongs to the same
 * person, and nothing of this device is seen or heard elsewhere, so nobody is asked. It says so and ends with one tap.
 */
export class Along {
  readonly id: string;
  readonly peer: string;
  private session: avSession.AVSession | null = null;
  private over: boolean = false;

  constructor(id: string, peer: string) {
    this.id = id;
    this.peer = peer;
  }

  /** HarmonyOS shows it with what plays, and only lets what it shows there be heard while the app is not seen. */
  async show(context: common.Context, from: string, stop: () => void): Promise<void> {
    try {
      const s = await avSession.createAVSession(context, 'Wunoo', 'audio');
      if (this.over) {
        await s.destroy();
        return;
      }
      this.session = s;
      s.on('pause', stop);
      s.on('stop', stop);
      await s.setAVMetadata({ assetId: this.id, title: say("Playing along with {}", from) });
      await s.setAVPlaybackState({ state: avSession.PlaybackState.PLAYBACK_STATE_PLAY });
      await s.activate();
    } catch (e) {
      console.warn(`nothing is shown of what is heard: ${(e as Error).message}`);
    }
  }

  end(): void {
    this.over = true;
    const s = this.session;
    this.session = null;
    s?.destroy().catch(() => {
      // It is gone already.
    });
  }
}
