import { KeyboardAvoidMode } from '@kit.ArkUI';
import { deviceInfo, pasteboard } from '@kit.BasicServicesKit';
import { FONT, Pill, Round } from '../parts/Look';
import { say } from '../parts/Say';
import { Peer, Player, Told } from '../parts/Told';
import { isOver, wunoo, Wunoo } from '../parts/Wunoo';

// These cannot come from another file.
@Extend(Text)
function big() {
  .fontFamily(FONT)
  .fontSize(22)
  .fontWeight(FontWeight.Bold)
  .fontColor($r('app.color.ink'))
  .maxLines(1)
  .textOverflow({ overflow: TextOverflow.Ellipsis })
}

@Extend(Text)
function plain() {
  .fontFamily(FONT)
  .fontSize(16)
  .fontColor($r('app.color.ink'))
}

@Extend(Text)
function small() {
  .fontFamily(FONT)
  .fontSize(14)
  .fontColor($r('app.color.muted'))
}

function kindIcon(kind: string): Resource {
  switch (kind) {
    case 'phone':
      return $r('app.media.phone');
    case 'tablet':
      return $r('app.media.tablet');
    case 'laptop':
      return $r('app.media.laptop');
    default:
      return $r('app.media.desktop');
  }
}

function about(d: Peer): string {
  if (d.status !== 'connected') {
    return say("Not here right now");
  }
  return d.battery === null ? say("Connected") : `${d.battery} %`;
}

/** Another device, and what it plays. */
@ComponentV2
struct DeviceCard {
  @Param @Require device: Peer;
  @Local w: Wunoo = wunoo;

  @Computed
  get here(): boolean {
    return this.device.status === 'connected';
  }

  @Computed
  get player(): Player | undefined {
    return this.here ? this.w.plays.get(this.device.id)?.[0] : undefined;
  }

  @Computed
  get ink(): Resource {
    return this.here ? $r('app.color.on_there') : $r('app.color.ink');
  }

  @Builder
  playing(p: Player) {
    Row({ space: 14 }) {
      if (p.art !== null) {
        Image(`data:image/png;base64,${p.art}`).width(60).height(60).borderRadius(14).objectFit(ImageFit.Cover)
      }
      Column({ space: 2 }) {
        Text(p.title === '' ? p.app : p.title).plain().fontWeight(FontWeight.Medium).fontColor(this.ink)
          .maxLines(2).textOverflow({ overflow: TextOverflow.Ellipsis })
        Text([p.artist, p.app].filter(t => t !== '').join(', ')).small().fontColor(this.ink)
          .maxLines(1).textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .alignItems(HorizontalAlign.Start)
      .layoutWeight(1)

      Round({
        icon: p.playing ? $r('app.media.pause') : $r('app.media.play'),
        label: p.playing ? say("Pause") : say("Play"),
        ink: $r('app.color.there'),
        fill: $r('app.color.on_there'),
        does: () => this.w.control(this.device.id, p, 'play_pause')
      })
    }
    .width('100%')

    Row({ space: 8 }) {
      if (p.can_previous) {
        Round({ icon: $r('app.media.previous'), label: say("Previous"), ink: this.ink, does: () => this.w.control(this.device.id, p, 'previous') })
      }
      if (p.can_next) {
        Round({ icon: $r('app.media.next'), label: say("Next"), ink: this.ink, does: () => this.w.control(this.device.id, p, 'next') })
      }
      // It comes to this device, so it has its colour.
      Row() {
        Pill({ text: say("Continue here"), fill: $r('app.color.here'), ink: $r('app.color.on_here'), wide: true, does: () => this.w.continueHere(this.device.id, p) })
      }
      .layoutWeight(1)
    }
    .width('100%')
  }

  build() {
    Column({ space: 12 }) {
      Row({ space: 12 }) {
        Image(kindIcon(this.device.kind)).width(26).height(26).fillColor(this.ink)
        Column() {
          Text(this.device.name).big().fontColor(this.ink)
          Text(about(this.device)).small().fontColor(this.ink)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        if (this.here) {
          Round({ icon: $r('app.media.bell'), label: say("Ring {}", this.device.name), ink: this.ink, does: () => this.w.ring(this.device.id) })
        }
        // What is sent to one that is not here goes once it is.
        Round({ icon: $r('app.media.up'), label: say("Send files to {}", this.device.name), ink: this.ink, does: () => {
          this.w.sendFiles(this.device);
        } })
      }
      .width('100%')

      if (this.player !== undefined) {
        this.playing(this.player)
      }
    }
    .width('100%')
    .padding({ left: 18, right: 12, top: 12, bottom: 12 })
    .borderRadius(28)
    .backgroundColor(this.here ? $r('app.color.there') : $r('app.color.surface'))
  }
}

@ComponentV2
struct NowPage {
  @Local w: Wunoo = wunoo;
  @Param wide: boolean = false;
  @Event adds: () => void = () => {
  };

  @Builder
  own() {
    Column({ space: 12 }) {
      Row({ space: 12 }) {
        Image(kindIcon(deviceInfo.deviceType === '2in1' ? 'laptop' : deviceInfo.deviceType)).width(26).height(26).fillColor($r('app.color.on_here'))
        Text(this.w.name).big().fontColor($r('app.color.on_here')).layoutWeight(1)
      }
      .width('100%')

      Text(this.w.paired.length === 0 ? say("Add your phone, your computer or a tablet, and they are one.") : say("What plays on your other devices can go on here."))
        .plain().fontColor($r('app.color.on_here'))
      if (this.w.paired.length === 0) {
        Pill({ text: say("Add a device"), fill: $r('app.color.on_here'), ink: $r('app.color.here'), wide: true, does: () => this.adds() })
      } else {
        // The system asks nobody if somebody presses this one.
        Row({ space: 8 }) {
          PasteButton({ text: PasteDescription.PASTE, buttonType: ButtonType.Capsule })
            .fontColor($r('app.color.here')).backgroundColor($r('app.color.on_here')).height(48)
            .onClick(async (_: ClickEvent, result: PasteButtonOnClickResult) => {
              if (result !== PasteButtonOnClickResult.SUCCESS) {
                return;
              }
              const text = (await pasteboard.getSystemPasteboard().getData()).getPrimaryText();
              if (text === undefined || text === '') {
                return;
              }
              for (const p of this.w.online) {
                this.w.give(text, p);
              }
            })
        }
      }
    }
    .alignItems(HorizontalAlign.Start)
    .width('100%')
    .padding(18)
    .borderRadius(28)
    .backgroundColor($r('app.color.here'))
  }

  @Builder
  others() {
    Column({ space: 8 }) {
      ForEach(this.w.paired, (d: Peer) => {
        DeviceCard({ device: d })
      }, (d: Peer) => `${d.id} ${d.status} ${d.name} ${d.battery}`)
    }
  }

  build() {
    Scroll() {
      if (this.wide) {
        Row({ space: 8 }) {
          Column() {
            this.own()
          }.layoutWeight(1)

          Column() {
            this.others()
          }.layoutWeight(1)
        }
        .alignItems(VerticalAlign.Top)
        .padding(12)
      } else {
        Column({ space: 8 }) {
          this.others()
          this.own()
        }
        .padding(12)
      }
    }
    .align(Alignment.Top)
    .width('100%')
    .height('100%')
  }
}

@ComponentV2
struct TransferRow {
  @Param @Require t: Told;
  @Local w: Wunoo = wunoo;

  private hint(): string {
    const who = this.w.nameOf(this.t.peer ?? '');
    switch (this.t.state) {
      case 'waiting':
        return say("Goes once {} is back", who);
      case 'paused':
        return say("Goes on once {} is back", who);
      case 'failed':
        return this.t.error ?? say("It did not arrive");
      case 'cancelled':
        return say("Cancelled");
      default:
        return this.t.outgoing === true ? say("To {}", who) : say("From {}", who);
    }
  }

  build() {
    Row({ space: 14 }) {
      Image(this.t.outgoing === true ? $r('app.media.up') : $r('app.media.down')).width(20).height(20)
        .fillColor(this.t.outgoing === true ? $r('app.color.on_there') : $r('app.color.on_here'))
        .padding(10).borderRadius(14).backgroundColor(this.t.outgoing === true ? $r('app.color.there') : $r('app.color.here'))
      Column({ space: 4 }) {
        Text(this.t.title ?? '').plain().fontWeight(FontWeight.Medium).maxLines(1).textOverflow({ overflow: TextOverflow.Ellipsis })
        if (this.t.state === 'active') {
          Progress({ value: this.t.done ?? 0, total: Math.max(1, this.t.total ?? 1), type: ProgressType.Linear }).color($r('app.color.here_words'))
        }
        Text(this.hint()).small().fontColor(this.t.state === 'failed' ? $r('app.color.danger') : $r('app.color.muted'))
      }
      .alignItems(HorizontalAlign.Start)
      .layoutWeight(1)

      if (!isOver(this.t)) {
        Round({ icon: $r('app.media.close'), label: say("Cancel"), does: () => this.w.cancel(this.t) })
      } else if (this.t.state === 'done' && this.t.outgoing !== true) {
        Pill({ text: say("Save"), does: () => {
          this.w.save(this.t);
        } })
      }
    }
    .width('100%')
    .padding({ top: 6, bottom: 6 })
  }
}

@ComponentV2
struct FilesPage {
  @Local w: Wunoo = wunoo;

  build() {
    Column() {
      if (this.w.transfers.length === 0) {
        Column({ space: 8 }) {
          Text(say("Nothing sent yet")).big()
          Text(say("Press the arrow on a device to send files to it. What it sends you is here.")).plain().fontColor($r('app.color.muted')).textAlign(TextAlign.Center)
        }
        .padding(32)
        .justifyContent(FlexAlign.Center)
        .layoutWeight(1)
      } else {
        Row() {
          Text(say("Transfers")).big().layoutWeight(1)
          Pill({ text: say("Clear finished"), does: () => this.w.clear() })
        }
        .width('100%')
        .padding(18)

        List() {
          ForEach(this.w.transfers, (t: Told) => {
            ListItem() {
              TransferRow({ t: t })
            }
          }, (t: Told) => `${t.id} ${t.state} ${t.done}`)
        }
        .padding({ left: 18, right: 18 })
        .layoutWeight(1)
      }
    }
    .width('100%')
    .height('100%')
  }
}

@ComponentV2
struct DevicesPage {
  @Local w: Wunoo = wunoo;
  @Local typed: string = '';
  /** The one that is asked about once more before it is removed. */
  @Local sure: string = '';

  @Builder
  part(title: string) {
    Text(title).fontFamily(FONT).fontSize(18).fontWeight(FontWeight.Bold).fontColor($r('app.color.ink')).margin({ top: 12 })
  }

  build() {
    Scroll() {
      Column({ space: 12 }) {
        Text(say("Add a device")).big()
        if (this.w.wrong !== '') {
          Text(this.w.wrong).plain().fontColor($r('app.color.danger'))
        }
        if (this.w.nearby.length > 0) {
          this.part(say("On this network"))
          ForEach(this.w.nearby, (d: Peer) => {
            Row({ space: 12 }) {
              Image(kindIcon(d.kind)).width(24).height(24).fillColor($r('app.color.ink'))
              Text(d.name).plain().layoutWeight(1)
              Pill({ text: say("Pair"), fill: $r('app.color.here'), ink: $r('app.color.on_here'), can: !this.w.pairs, does: () => this.w.pair(d) })
            }
            .width('100%')
          }, (d: Peer) => d.id + d.name)
        }
        Text(say("Pairing with another computer? Enter its address or paste its link.")).plain().fontColor($r('app.color.muted'))
        TextInput({ text: $$this.typed, placeholder: '192.168.1.20 or wunoo://…' })
          .fontFamily(FONT).height(52).backgroundColor($r('app.color.surface')).fontColor($r('app.color.ink'))
          .onSubmit(() => this.w.pairWith(this.typed))
        Pill({ text: say("Connect"), can: this.typed.trim() !== '', wide: true, does: () => this.w.pairWith(this.typed) })
        if (this.w.link === '') {
          Pill({ text: say("Show a code for another phone"), wide: true, does: () => this.w.makeLink() })
        } else {
          Column({ space: 12 }) {
            QRCode(this.w.link).width(240).height(240).color('#101326').backgroundColor(Color.White)
            Text(say("Open Wunoo on the phone and point it at this code. It joins all the devices you already have.")).plain().textAlign(TextAlign.Center)
            Pill({ text: say("Done"), does: () => this.w.closeLink() })
          }
          .width('100%')
          .padding(20)
          .borderRadius(28)
          .backgroundColor($r('app.color.surface'))
        }
        if (this.w.paired.length > 0) {
          this.part(say("Your devices"))
          ForEach(this.w.paired, (d: Peer) => {
            Row({ space: 12 }) {
              Image(kindIcon(d.kind)).width(24).height(24).fillColor($r('app.color.ink'))
              Column() {
                Text(d.name).plain().fontWeight(FontWeight.Medium)
                Text(about(d)).small()
              }
              .alignItems(HorizontalAlign.Start)
              .layoutWeight(1)

              Pill({ text: this.sure === d.id ? say("From all your devices?") : say("Remove"), ink: $r('app.color.danger'), does: () => {
                if (this.sure === d.id) {
                  this.w.unpair(d);
                } else {
                  this.sure = d.id;
                }
              } })
            }
            .width('100%')
          }, (d: Peer) => d.id + d.name + d.status)
        }
        this.part(say("This device"))
        TextInput({ text: this.w.name }).fontFamily(FONT).height(52).backgroundColor($r('app.color.surface')).fontColor($r('app.color.ink'))
          .accessibilityText(say("Name shown on your other devices"))
          .onChange((t: string) => this.w.rename(t))
        Row() {
          Text(say("What is copied elsewhere can be pasted here")).plain().layoutWeight(1)
          Toggle({ type: ToggleType.Switch, isOn: this.w.pastes }).selectedColor($r('app.color.here')).onChange((on: boolean) => this.w.setPastes(on))
        }
        .width('100%')
      }
      .alignItems(HorizontalAlign.Start)
      .constraintSize({ maxWidth: 640 })
      .padding(18)
    }
    .align(Alignment.Top)
    .width('100%')
    .height('100%')
  }
}

@Entry
@ComponentV2
struct Index {
  @Local w: Wunoo = wunoo;
  @Local page: number = 0;
  @Local wide: boolean = false;
  private tabs: TabsController = new TabsController();

  aboutToAppear(): void {
    this.getUIContext().getFont().registerFont({ familyName: FONT, familySrc: $rawfile('FamiljenGrotesk.ttf') });
    this.getUIContext().setKeyboardAvoidMode(KeyboardAvoidMode.RESIZE);
  }

  @Builder
  tab(icon: Resource, text: string, at: number) {
    Column({ space: 4 }) {
      Image(icon).width(24).height(24).fillColor(this.page === at ? $r('app.color.here_words') : $r('app.color.muted'))
      Text(text).fontFamily(FONT).fontSize(13).fontWeight(FontWeight.Medium).fontColor(this.page === at ? $r('app.color.here_words') : $r('app.color.muted'))
    }
    .justifyContent(FlexAlign.Center)
    .width('100%')
    .height(64)
  }

  /** What nobody may miss lies over the page. */
  @Builder
  sheet(title: string, text: string, yes: string, no: string, onYes: () => void, onNo: () => void) {
    Column({ space: 16 }) {
      Text(title).fontFamily(FONT).fontSize(24).fontWeight(FontWeight.Bold).fontColor($r('app.color.ink')).textAlign(TextAlign.Center)
      Text(text).plain().textAlign(TextAlign.Center)
      Pill({ text: yes, fill: $r('app.color.here'), ink: $r('app.color.on_here'), wide: true, does: () => onYes() })
      if (no !== '') {
        Pill({ text: no, wide: true, does: () => onNo() })
      }
    }
    .constraintSize({ maxWidth: 440 })
    .padding(24)
    .margin(16)
    .borderRadius(28)
    .backgroundColor($r('app.color.surface'))
  }

  build() {
    Stack() {
      Tabs({ barPosition: this.wide ? BarPosition.Start : BarPosition.End, controller: this.tabs, index: this.page }) {
        TabContent() {
          NowPage({ wide: this.wide, adds: () => this.tabs.changeIndex(2) })
        }.tabBar(this.tab($r('app.media.now'), say("Now"), 0))

        TabContent() {
          FilesPage()
        }.tabBar(this.tab($r('app.media.files'), say("Files"), 1))

        TabContent() {
          DevicesPage()
        }.tabBar(this.tab($r('app.media.devices'), say("Devices"), 2))
      }
      .vertical(this.wide)
      .barWidth(this.wide ? 96 : '100%')
      .barHeight(this.wide ? 240 : 64)
      .onChange((to: number) => {
        this.page = to;
      })

      if (this.w.toast !== '') {
        Text(this.w.toast).fontFamily(FONT).fontSize(16).fontColor($r('app.color.ground')).backgroundColor($r('app.color.ink'))
          .padding({ left: 20, right: 20, top: 12, bottom: 12 }).borderRadius(24).margin({ left: 16, right: 16, bottom: 84 })
          .onClick(() => {
            this.w.toast = '';
          })
          .transition(TransitionEffect.OPACITY.animation({ duration: 200 }))
      }
      if (this.w.code !== null || this.w.arrival !== null || this.w.rings !== '') {
        Column() {
          if (this.w.rings !== '') {
            this.sheet(say("Here I am"), say("{} is looking for this device", this.w.nameOf(this.w.rings)), say("Found it"), '', () => this.w.found(), () => {
            })
          } else if (this.w.code !== null) {
            this.sheet(this.w.code.code, say("Does {} show the same number?", this.w.code.name), say("They match"), say("They don't"),
              () => this.w.confirm(true), () => this.w.confirm(false))
          } else if (this.w.arrival !== null) {
            this.sheet(this.w.arrival.item.title === '' ? say("Open the link") : this.w.arrival.item.title, say("From {}", this.w.nameOf(this.w.arrival.from)),
              say("Continue here"), say("Not now"), () => {
                if (this.w.arrival !== null) {
                  this.w.open(this.w.arrival);
                }
              }, () => {
                this.w.arrival = null;
              })
          }
        }
        .justifyContent(FlexAlign.Center)
        .width('100%')
        .height('100%')
        .backgroundColor('#99101326')
        .onClick(() => {
          // What lies below is not to be pressed meanwhile.
        })
      }
    }
    .alignContent(Alignment.Bottom)
    .width('100%')
    .height('100%')
    .backgroundColor($r('app.color.ground'))
    .onAreaChange((_: Area, now: Area) => {
      this.wide = Number(now.width) >= 700;
    })
  }
}
