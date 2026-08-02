# Setting up Sift

Sift copies music from your computer to the media server and sorts it into
folders on the way. Setup takes about two minutes, once.

You don't need to open a terminal or type any commands.

---

## Before you start

You need **one thing** from whoever runs the server: a **setup code**. It's a
single line that looks like this:

```
SIFT-eyJoIjoibWVkaWEuZXhhbXBsZS5jb20iLCJwIjoyMiwidSI6InNpZnQifQ
```

Ask them to send it to you.

If your code includes network access, **treat it like a password** — don't post
it anywhere public. It usually only works once, so it's not much use to anyone
after you've finished setup, but until then it's a way onto the private network.

---

## The steps

**1. Welcome** — Read it, click *Start*.

**2. Setup code** — Paste the line into the box and click *Continue*.

If it says the code doesn't look right, you probably missed a character when
copying. Copy the whole line again, including the `SIFT-` at the front.

**3. Network** *(only if your setup code includes it)* — Click *Install
Tailscale*.

The media server isn't on the public internet. Tailscale makes a private link
between your computer and it. Sift downloads and installs it for you.

Windows will pop up a box asking for permission to install. **That's expected —
click Yes.** Nothing works if you click No.

Once it's installed, click *Join the network*. You won't need to make an account
or sign in to anything; the setup code already contains everything needed.

**4. Your key** — Click *Create my key*.

This makes a private key on your computer. Think of it as a house key: it's how
the server knows it's you. It never leaves your machine, and nobody — including
the person running the server — ever needs to see the private half.

Sift then shows a line of text starting with `ssh-ed25519`. Click *Copy this
line* and send it to whoever runs the server. They'll add it on their end and
tell you when it's done.

**Then wait for them to confirm** before clicking *They've added it*. Clicking
early just means the next step fails and you try again — nothing breaks.

**5. Test** — Click *Test the connection*.

You want three ticks: connected, can save music, and some amount of free space.
Then click *All done*.

---

## Using it

1. Click **Open folder** and pick a folder of music.
2. Sift reads the tags already in the files and shows you the folders it would
   create on the server.
3. Anything greyed out is **already on the server** — it won't be sent again.
4. Anything **pink** needs you: usually a missing artist or album name. Click it
   and type the right one in the panel on the right.
5. Click **Move** when you're happy.

Nothing is sent until you click Move. Looking around is always safe.

---

## If something goes wrong

**"Couldn't reach the server"** — Open the Tailscale app and check it says
you're connected, then click *Try again*.

**"That network key has expired or already been used"** — Network keys are
usually single-use and stop working once you've joined. If you're setting up a
second computer, ask for a fresh setup code.

**"The server didn't accept your key yet"** — Whoever runs the server hasn't
added your line yet, or added it slightly wrong. Send them the line again.

**"Sift can't write to the music folder"** — Your account doesn't have
permission yet. This one has to be fixed on the server; send them a screenshot.

**You moved something by mistake** — There's an *Undo this move* button right
where the progress bar was. It puts the files back and removes them from the
server. It stays available until you start another move.

---

## Things worth knowing

- **Sift never changes your music files.** It doesn't rewrite tags or rename
  anything on your computer. It only decides where files go on the server.
- **"Delete source after verify" is on by default.** That means files are
  removed from your computer once the server confirms it received them
  correctly. If you'd rather keep both copies, turn it off in Settings (the gear
  in the bottom-left corner).
- **Running Sift on the same folder twice is safe.** The second time, it checks
  what the server already has and skips it.
- **Purple albums aren't errors.** They mean the album isn't in MusicBrainz, the
  free music database. You can add it if you like — there's a button — but you
  can also just ignore it and move the music anyway.
