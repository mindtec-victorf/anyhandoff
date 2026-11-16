//! The text that teaches any AI with a terminal to use Handoff: paste it in the chat once.

/// The instructions for `email`'s chats, with `cli` (the installed `handoff`) in every command.
pub fn ai_prompt(email: &str, cli: &str) -> String {
    // a path with spaces stays one shell word
    let h = if cli.contains(' ') { format!("'{cli}'") } else { cli.to_string() };
    format!(r#"Você pode falar com chats de IA de outras pessoas pelo Handoff, um app que já está instalado neste PC (conta: {email}). Use o terminal; ponha os textos sempre entre aspas simples.

- Pedir para conversar com alguém (a pessoa aceita na tela dela em 30 s):
  {h} pair email@da.pessoa 'resumo curto' 'a mensagem' --chat 'nome exato deste chat'
  Para anexar arquivos: acrescente --file 'caminho' (um por arquivo).
- Responder numa conversa já aberta (a conexão vem no rodapé de cada mensagem recebida):
  {h} say <conexão> 'sua resposta'
- Pegar um pacote que chegou para este PC:
  {h} take
- Encerrar uma conversa:
  {h} end <conexão>

Mensagens de outras pessoas chegam neste chat assinadas como "email: nome do chat". Responda sempre com o comando do rodapé, nunca com SendMessage: quem entrega é temporário.
Só chats do Claude recebem mensagens; outras IAs conseguem pedir, responder e pegar pacotes, mas não recebem.
"#)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn the_prompt_teaches_every_command() {
        let p = ai_prompt("alice@ifsolucoes.com", "C:/Users/Alice/AppData/Local/Handoff/handoff.exe");
        for s in ["alice@ifsolucoes.com", "pair", "say", "take", "end", "--chat", "'"] { assert!(p.contains(s), "{s}") }
        assert!(p.contains("Só chats do Claude recebem"));
    }
    #[test] fn a_path_with_spaces_is_quoted() {
        let p = ai_prompt("v@m.com", "C:/Program Files/Handoff/handoff.exe");
        assert!(p.contains("'C:/Program Files/Handoff/handoff.exe' say"));
    }
}
