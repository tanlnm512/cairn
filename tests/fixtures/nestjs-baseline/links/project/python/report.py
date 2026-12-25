from python.shapes import Square, unit_square


def total_area(sides):
    return sum(square_area(side) for side in sides)


def square_area(side):
    square = Square(side)
    return square.area()


def summary():
    return unit_square().describe()
