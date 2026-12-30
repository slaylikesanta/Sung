def lib():
    return "var lib = {};"


def core():
    # A riddle is solved by reading it backwards, and only with this player.
    return """
    var jsc = {default(ask) {
      const player = ask.type === "player" ? "made of " + ask.player : ask.preprocessed_player;
      if (!player.startsWith("made of ")) throw "no player";
      const solve = (riddle) => [riddle, [...riddle].reverse().join("")];
      return {
        type: "result",
        preprocessed_player: player,
        responses: ask.requests.map((one) => ({
          type: "result", data: Object.fromEntries(one.challenges.map(solve)),
        })),
      };
    }};
    """
