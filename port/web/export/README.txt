Skies of Arcadia Legends - web export
=====================================

This folder is the game running in a browser. A browser does not run it from
the files directly: it has to be served by a small local server.

Windows
  1. Extract the whole folder from the zip first.
  2. Double-click start-windows.bat. A black window opens and stays open: it is
     the server. Your browser opens the game.
  3. If Windows asks whether to run it, allow it. Nothing is installed and
     nothing is reachable from other computers.
  4. Close the black window when you are done.

  If the browser does not open, type the address the black window shows
  (http://localhost:8034/) into Chrome or Edge.

  Without PowerShell, any static server does: with Python installed, run
      python -m http.server 8034
  in this folder and open http://localhost:8034/

macOS, Linux
      python3 -m http.server 8034
  in this folder, then open http://localhost:8034/

Browser
  A recent Chrome or Edge. The page says so when the browser lacks what it needs.

Controls
  Enter            starts the page, and is START in the game
  Space, Enter or a click on the picture
                   go on to the next line of a dialogue
  Z X A S          A B X Y
  C                Z
  Q W              L R
  arrow keys       control pad

This folder holds the game's code and data. It is for the owner of the game:
do not publish it.
