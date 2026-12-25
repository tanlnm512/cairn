export class Widget {
  render(): string {
    return this.frame(this.title());
  }

  title(): string {
    return "widget";
  }

  frame(text: string): string {
    return "[" + text + "]";
  }
}

export class Gadget {
  render(): string {
    return "gadget";
  }

  spin(): string {
    return "spinning";
  }
}

export class LabelledWidget extends Widget {
  caption(): string {
    return this.title() + this.suffix();
  }

  suffix(): string {
    return "!";
  }
}

export class Board {
  protected readonly gadget: Gadget;
}

export class SpinningBoard extends Board {
  play(): string {
    return this.gadget.spin();
  }
}
