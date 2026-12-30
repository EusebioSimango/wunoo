// What every page is made of. Cobalt is this device, marigold any other. The colours are in the folder
// "resources", for light and dark, and come from colours.rs in the core.

export const FONT: string = 'Familjen';

/** A word in a full round shape. */
@ComponentV2
export struct Pill {
  @Param text: string = '';
  @Param fill: ResourceColor = $r('app.color.raised');
  @Param ink: ResourceColor = $r('app.color.ink');
  @Param wide: boolean = false;
  @Param can: boolean = true;
  @Event does: () => void = () => {
  };

  build() {
    Button({ type: ButtonType.Capsule, stateEffect: true }) {
      Text(this.text).fontFamily(FONT).fontSize(16).fontWeight(FontWeight.Medium).fontColor(this.ink).maxLines(1)
        .padding({ left: 20, right: 20 })
    }
    .height(48)
    .width(this.wide ? '100%' : 'auto')
    .backgroundColor(this.fill)
    .enabled(this.can)
    .onClick(() => this.does())
  }
}

/** A sign to press. `label` is what a screen reader says. */
@ComponentV2
export struct Round {
  @Param icon: Resource = $r('app.media.more');
  @Param label: string = '';
  @Param ink: ResourceColor = $r('app.color.ink');
  @Param fill: ResourceColor = Color.Transparent;
  @Event does: () => void = () => {
  };

  build() {
    Button({ type: ButtonType.Circle, stateEffect: true }) {
      Image(this.icon).width(24).height(24).fillColor(this.ink)
    }
    .width(48)
    .height(48)
    .backgroundColor(this.fill)
    .accessibilityText(this.label)
    .onClick(() => this.does())
  }
}
