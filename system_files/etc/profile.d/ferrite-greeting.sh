# Show the Ferrite fastfetch greeting once per interactive login shell.
# Opt out with:  touch ~/.config/ferrite/no-greeting
case $- in *i*) ;; *) return 0 2>/dev/null ;; esac
if [ -z "$FERRITE_GREETED" ] && [ ! -e "$HOME/.config/ferrite/no-greeting" ] \
   && command -v fastfetch >/dev/null 2>&1; then
    export FERRITE_GREETED=1
    fastfetch
fi
