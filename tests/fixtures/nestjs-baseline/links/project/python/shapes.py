class Shape:
    def area(self):
        return 0

    def describe(self):
        return "area %d" % self.area()


class Square(Shape):
    def __init__(self, side):
        self.side = side

    def area(self):
        return self.side * self.side


def unit_square():
    return Square(1)
