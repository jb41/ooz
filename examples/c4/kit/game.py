"""Connect Four: 6 rows x 7 columns. Row 0 is the top. 0 = empty, 1 = first player, 2 = second player."""
ROWS, COLS = 6, 7


def new_board():
    return [[0] * COLS for _ in range(ROWS)]


def legal_moves(board):
    return [c for c in range(COLS) if board[0][c] == 0]


def drop(board, col, player):
    """Put player's piece into col (in place); returns the row it landed in. Raises ValueError if the move is illegal."""
    if not (isinstance(col, int) and 0 <= col < COLS) or board[0][col] != 0:
        raise ValueError(f"illegal move {col!r}")
    for r in range(ROWS - 1, -1, -1):
        if board[r][col] == 0:
            board[r][col] = player
            return r
    raise ValueError(f"illegal move {col!r}")


def winner(board):
    """1 or 2 if that player has four in a row, else 0."""
    for r in range(ROWS):
        for c in range(COLS):
            p = board[r][c]
            if p == 0:
                continue
            for dr, dc in ((0, 1), (1, 0), (1, 1), (1, -1)):
                rr, cc = r + 3 * dr, c + 3 * dc
                if 0 <= rr < ROWS and 0 <= cc < COLS and all(board[r + i * dr][c + i * dc] == p for i in range(4)):
                    return p
    return 0


def full(board):
    return all(board[0][c] != 0 for c in range(COLS))


def show(board):
    marks = {0: ".", 1: "X", 2: "O"}
    rows = [" ".join(marks[v] for v in row) for row in board]
    return "\n".join(rows + [" ".join(str(c) for c in range(COLS))])
