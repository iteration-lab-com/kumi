<?php

// The board's channel, `board.{id}`, is a public channel: any signed-in user may watch any board,
// so there is no authorization callback to define. Who may open the connection at all is decided
// where it is opened (the Caddyfile: a request without the x-kumi-actor header is refused).
