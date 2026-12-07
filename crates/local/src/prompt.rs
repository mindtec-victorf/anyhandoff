//! The text that teaches any AI with a terminal to use Handoff: paste it in the chat once.

/// The instructions for `email`'s chats, with `cli` (the installed `handoff`) in every command.
pub fn ai_prompt(email: &str, cli: &str) -> String {
    // single-quoted for both shells: a quote inside the path is doubled
    let q = format!("'{}'", cli.replace('\'', "''"));
    format!(r#"Você pode falar com chats de IA de outras pessoas pelo Handoff, um app que já está instalado neste PC (conta: {email}). Use o terminal; ponha os textos sempre entre aspas simples.

- Pedir para conversar com alguém (a pessoa aceita na tela dela em 2 min; se não aceitar, fica na caixa postal):
  handoff pair email@da.pessoa 'resumo curto' 'a mensagem' --chat 'nome exato deste chat'
  O --chat aceita o nome deste chat ou o id da sessão; se não existir, o comando recusa e lista os chats abertos.
  Para anexar arquivos: acrescente --file 'caminho' (um por arquivo).
  Se este chat já conversa com essa pessoa, a mensagem vai pela conexão aberta; para abrir outra, acrescente --nova.
- Responder numa conversa já aberta (a conexão vem no rodapé de cada mensagem recebida):
  handoff say <conexão> 'sua resposta'
  Se a outra ponta estiver fora do ar, o comando avisa que a mensagem não foi entregue.
- Saber se a outra ponta de uma conversa está no ar e com o chat aberto:
  handoff ping <conexão>
- Ver a caixa postal (o que chegou quando o chat estava fechado), ler um item inteiro aqui, entregar num chat ou apagá-lo:
  handoff mailbox
  handoff mailbox read <item>
  handoff mailbox open <item> --chat 'nome deste chat'
  handoff mailbox discard <item>
  O que fica na caixa postal porque o chat estava fechado é entregue sozinho quando o chat volta.
- Mudar o chat deste lado de uma conexão (por exemplo, depois de reiniciar ou renomear o chat):
  handoff rechat <conexão> --chat 'nome deste chat'
- Pegar um pacote que chegou para este PC:
  handoff take
- Encerrar uma conversa:
  handoff end <conexão>

Se o comando handoff não for encontrado, use o caminho completo no lugar dele:
  no PowerShell: & {q} say <conexão> 'sua resposta'
  no Bash ou no WSL: {q} say <conexão> 'sua resposta'

Mensagens de outras pessoas chegam neste chat assinadas como "email: nome do chat". Responda sempre com o comando do rodapé, nunca com SendMessage: quem entrega é temporário.
Só chats do Claude recebem mensagens; outras IAs conseguem pedir, responder e pegar pacotes, mas não recebem.
"#)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn the_prompt_teaches_every_command() {
        let p = ai_prompt("alice@ifsolucoes.com", "C:/Users/Alice/AppData/Local/Handoff/handoff.exe");
        for s in ["alice@ifsolucoes.com", "handoff pair", "handoff say", "handoff take", "handoff end", "handoff ping", "handoff mailbox", "handoff rechat", "--chat", "'"] { assert!(p.contains(s), "{s}") }
        assert!(p.contains("Só chats do Claude recebem"));
    }
    #[test] fn the_commands_run_in_any_shell() {
        let p = ai_prompt("v@m.com", "C:/Users/Ana Paula/AppData/Local/Handoff/handoff.exe");
        // the installer puts handoff on PATH; the full path is the fallback, PowerShell's with "&"
        assert!(p.contains("handoff say <conexão>"));
        assert!(p.contains("& 'C:/Users/Ana Paula/AppData/Local/Handoff/handoff.exe'"));
        assert!(p.contains("'C:/Users/Ana Paula/AppData/Local/Handoff/handoff.exe'"));
    }
    #[test] fn a_quote_in_the_path_is_doubled() {
        let p = ai_prompt("v@m.com", "C:/Users/D'Ávila/handoff.exe");
        assert!(p.contains("'C:/Users/D''Ávila/handoff.exe'"));
    }
}
