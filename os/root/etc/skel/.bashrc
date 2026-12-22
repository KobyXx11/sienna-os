[[ $- != *i* ]] && return
export EDITOR=msedit
alias ls='eza' ll='eza -lah --git' cat='bat -pp' edit='msedit' top='btm' grep='grep --color=auto' open='sienna-apps open'
PS1='\[\e[38;5;173m\]\u\[\e[0m\] \[\e[1m\]\W\[\e[0m\] \[\e[38;5;245m\]\$\[\e[0m\] '
PROMPT_COMMAND='printf "\033]0;%s\007" "${PWD/#$HOME/\~}"'
HISTSIZE=10000 HISTCONTROL=ignoreboth
shopt -s histappend checkwinsize
[ -r /usr/share/bash-completion/bash_completion ] && . /usr/share/bash-completion/bash_completion
